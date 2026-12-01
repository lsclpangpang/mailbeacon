//! IMAP 下载协议校验：只有匹配命令的 tagged OK 才能确认查询、原文或邮件消失。

use crate::{
    auto_download::Checkpoint,
    imap::{self, Folder, OP_TIMEOUT},
};
use anyhow::{Context, Result, anyhow, bail};
use async_imap::{
    Session,
    imap_proto::{
        AttributeValue, MailboxDatum, MailboxListData, MessageSection, NameAttribute, RequestId,
        Response, ResponseCode, SectionPath, Status as ImapStatus,
    },
};
use std::collections::HashMap;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

/// 超过 512 KiB 的邮件在后台下载/备份时改走分片空闲超时拉取，避免 60s 固定墙钟超时误杀大附件。
pub(crate) const LARGE_MESSAGE_THRESHOLD: u32 = 512 * 1024;

#[derive(Clone, Debug, Default)]
pub(crate) struct MessageProbe {
    pub size: Option<u32>,
    pub date: i64,
    pub header: Option<Vec<u8>>,
    pub flags: Option<(bool, bool)>,
}

pub(crate) enum ArchiveData {
    ListedMailbox(MailboxListData<'static>),
    MailboxStatus {
        folder: String,
        messages: Option<u32>,
        validity: Option<u32>,
        uid_next: Option<u32>,
        highest_modseq: Option<u64>,
    },
    Uids(Vec<u32>),
    Exists(u32),
    Validity(u32),
    Next(u32),
    HighestModSeq(u64),
    Message {
        uid: Option<u32>,
        raw: Option<Vec<u8>>,
        header: Option<Vec<u8>>,
        date: i64,
        /// RFC822.SIZE
        size: Option<u32>,
        /// (\Seen, \Flagged)
        flags: Option<(bool, bool)>,
        deleted: bool,
        gm_msgid: Option<u64>,
        gm_thrid: Option<u64>,
        gm_labels: Option<Vec<String>>,
        #[allow(dead_code)]
        modseq: Option<u64>,
    },
    /// A partial BODY[] response must never be mistaken for a complete message.
    Chunk {
        uid: Option<u32>,
        raw: Vec<u8>,
        offset: u32,
        date: i64,
        size: Option<u32>,
    },
}

/// 解析 IMAP `INTERNALDATE`（兼顾前导空格补齐的单数字日期，如 `" 1-Dec-2026 09:41:00 +0800"`）。
pub(crate) fn parse_internal_date(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    chrono::DateTime::parse_from_str(trimmed, "%d-%b-%Y %H:%M:%S %z")
        .or_else(|_| chrono::DateTime::parse_from_str(raw, "%e-%b-%Y %H:%M:%S %z"))
        .ok()
        .map(|date| date.timestamp_millis())
}

fn archive_data(response: &Response<'_>) -> Option<ArchiveData> {
    match response {
        Response::MailboxData(MailboxDatum::Status { mailbox, status }) => {
            use async_imap::imap_proto::StatusAttribute;
            Some(ArchiveData::MailboxStatus {
                folder: mailbox.to_string(),
                messages: status.iter().find_map(|a| match a {
                    StatusAttribute::Messages(n) => Some(*n),
                    _ => None,
                }),
                validity: status.iter().find_map(|a| match a {
                    StatusAttribute::UidValidity(n) => Some(*n),
                    _ => None,
                }),
                uid_next: status.iter().find_map(|a| match a {
                    StatusAttribute::UidNext(n) => Some(*n),
                    _ => None,
                }),
                highest_modseq: status.iter().find_map(|a| match a {
                    StatusAttribute::HighestModSeq(n) => Some(*n),
                    _ => None,
                }),
            })
        }
        Response::MailboxData(MailboxDatum::Exists(count)) => Some(ArchiveData::Exists(*count)),
        Response::MailboxData(MailboxDatum::List(data)) => {
            Some(ArchiveData::ListedMailbox(data.clone().into_owned()))
        }
        Response::MailboxData(MailboxDatum::Search(uids)) => Some(ArchiveData::Uids(uids.clone())),
        Response::Data {
            status: ImapStatus::Ok,
            outcome,
        } => match outcome.code {
            Some(ResponseCode::UidValidity(value)) => Some(ArchiveData::Validity(value)),
            Some(ResponseCode::UidNext(value)) => Some(ArchiveData::Next(value)),
            Some(ResponseCode::HighestModSeq(value)) => Some(ArchiveData::HighestModSeq(value)),
            _ => None,
        },
        Response::Fetch(_, attributes) => {
            let uid = attributes.iter().find_map(|attribute| {
                if let AttributeValue::Uid(value) = attribute {
                    Some(*value)
                } else {
                    None
                }
            });
            let raw = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::BodySection {
                    section: None,
                    index: None,
                    data: Some(raw),
                }
                | AttributeValue::Rfc822(Some(raw)) => Some(raw.as_ref().to_vec()),
                _ => None,
            });
            let header = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::BodySection {
                    section: Some(SectionPath::Full(MessageSection::Header)),
                    index: None,
                    data: Some(data),
                }
                | AttributeValue::Rfc822Header(Some(data)) => Some(data.as_ref().to_vec()),
                _ => None,
            });
            let mut deleted = false;
            let flags = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::Flags(list) => {
                    deleted = list.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted"));
                    Some((
                        list.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")),
                        list.iter().any(|f| f.eq_ignore_ascii_case("\\Flagged")),
                    ))
                }
                _ => None,
            });
            let gm_msgid = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::GmailMsgId(id) => Some(*id),
                _ => None,
            });
            let gm_thrid = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::GmailThrId(id) => Some(*id),
                _ => None,
            });
            let gm_labels = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::GmailLabels(labels) => Some(
                    labels
                        .iter()
                        .map(|l| imap::normalize_gmail_label(l))
                        .collect(),
                ),
                _ => None,
            });
            let modseq = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::ModSeq(ms) => Some(*ms),
                _ => None,
            });
            let date = attributes
                .iter()
                .find_map(|attribute| {
                    if let AttributeValue::InternalDate(value) = attribute {
                        parse_internal_date(value)
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let size = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::Rfc822Size(size) => Some(*size),
                _ => None,
            });
            if let Some((offset, bytes)) = attributes.iter().find_map(|attribute| match attribute {
                AttributeValue::BodySection {
                    section: None,
                    index: Some(offset),
                    data: Some(bytes),
                } => Some((*offset, bytes)),
                _ => None,
            }) {
                return Some(ArchiveData::Chunk {
                    uid,
                    raw: bytes.as_ref().to_vec(),
                    offset,
                    date,
                    size,
                });
            }
            Some(ArchiveData::Message {
                uid,
                raw,
                header,
                date,
                size,
                flags,
                deleted,
                gm_msgid,
                gm_thrid,
                gm_labels,
                modseq,
            })
        }
        _ => None,
    }
}

// async-imap 的部分流式助手不验证命令末尾状态。归档必须先收到对应 tagged OK，
// 才能把 LIST/SEARCH/FETCH/EXAMINE 的数据视为成功，避免把拒绝或断线当空邮箱。
/// 超时或断线：命令的结果未知，这条连接也不能再用。
/// 其余错误（服务器回 NO/BAD、不支持某个功能等）只是这个命令没执行，连接照常可用。
pub(crate) fn connection_problem(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.is::<std::io::Error>()
            || c.is::<tokio::time::error::Elapsed>()
            || matches!(
                c.downcast_ref::<crate::proxy::ProxyError>(),
                Some(
                    crate::proxy::ProxyError::Unreachable(_)
                        | crate::proxy::ProxyError::ConnectFailed(_)
                )
            )
            || matches!(
                c.downcast_ref::<async_imap::error::Error>(),
                Some(async_imap::error::Error::Io(_) | async_imap::error::Error::ConnectionLost)
            )
    })
}

pub(crate) async fn checked_command<T>(
    session: &mut Session<T>,
    command: &str,
) -> Result<Vec<ArchiveData>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let tag = session.run_command(command).await?;
    finish_command(session, tag).await
}

/// 读到 `tag` 的最终答复为止；只有 OK 才算成功，NO/BAD 报错。
pub(crate) async fn finish_command<T>(
    session: &mut Session<T>,
    tag: RequestId,
) -> Result<Vec<ArchiveData>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let mut responses = Vec::new();
    loop {
        let response = session.read_response().await?.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "服务器未确认命令完成，连接已断开",
            )
        })?;
        match response.parsed() {
            Response::Done {
                tag: done,
                status,
                outcome,
            } => {
                if done != &tag {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "服务器返回了不匹配的命令完成标记",
                    )
                    .into());
                }
                return match status {
                    ImapStatus::Ok => Ok(responses),
                    ImapStatus::No => {
                        Err(async_imap::error::Error::No(format!("{outcome:?}")).into())
                    }
                    ImapStatus::Bad => {
                        Err(async_imap::error::Error::Bad(format!("{outcome:?}")).into())
                    }
                    _ => Err(async_imap::error::Error::ConnectionLost.into()),
                };
            }
            Response::Data {
                status: ImapStatus::Bye,
                ..
            } => return Err(async_imap::error::Error::ConnectionLost.into()),
            other => {
                if let Some(data) = archive_data(other) {
                    responses.push(data);
                }
            }
        }
    }
}

pub(crate) fn quoted_mailbox(folder: &str) -> Result<String> {
    if folder.chars().any(char::is_control) {
        bail!("服务器文件夹名称包含无效控制字符");
    }
    Ok(format!(
        "\"{}\"",
        folder.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

pub(crate) async fn checked_folders<T>(session: &mut Session<T>) -> Result<Vec<Folder>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let responses = timeout(OP_TIMEOUT, checked_command(session, "LIST \"\" \"*\""))
        .await
        .context("读取文件夹超时")??;
    let mut folders = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for response in responses {
        if let ArchiveData::ListedMailbox(data) = response {
            if !data
                .name_attributes
                .iter()
                .any(|attr| matches!(attr, NameAttribute::NoSelect))
                && seen.insert(data.name.to_string())
            {
                folders.push(Folder {
                    path: data.name.to_string(),
                    name: imap::decode_mutf7(&data.name),
                    role: "other".into(),
                });
            }
        }
    }
    folders.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(folders)
}

pub(crate) async fn checked_boundary<T>(
    session: &mut Session<T>,
    folder: &str,
) -> Result<Checkpoint>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let command = format!("EXAMINE {}", quoted_mailbox(folder)?);
    let responses = timeout(OP_TIMEOUT, checked_command(session, &command))
        .await
        .context("读取文件夹超时")??;
    let mut validity = None;
    let mut next = None;
    for response in responses {
        match response {
            ArchiveData::Validity(value) => validity = Some(value),
            ArchiveData::Next(value) => next = Some(value),
            _ => {}
        }
    }
    Ok(Checkpoint {
        uid_validity: validity
            .filter(|value| *value > 0)
            .ok_or_else(|| anyhow!("服务器未提供 UIDVALIDITY"))?,
        last_uid: next
            .filter(|value| *value > 0)
            .ok_or_else(|| anyhow!("服务器未提供 UIDNEXT"))?
            - 1,
    })
}

pub(crate) async fn checked_search<T>(
    session: &mut Session<T>,
    start: u32,
    end: u32,
) -> Result<Vec<u32>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let command = format!("UID SEARCH UID {start}:{end}");
    let responses = timeout(OP_TIMEOUT, checked_command(session, &command))
        .await
        .context("查询邮件超时")??;
    let mut uids = Vec::new();
    let mut reported = false;
    for response in responses {
        if let ArchiveData::Uids(found) = response {
            reported = true;
            uids.extend(
                found
                    .iter()
                    .copied()
                    .filter(|uid| *uid >= start && *uid <= end),
            );
        }
    }
    if !reported {
        bail!("服务器未返回邮件查询结果");
    }
    uids.sort_unstable();
    uids.dedup();
    Ok(uids)
}

pub(crate) async fn checked_raw_message<T>(
    session: &mut Session<T>,
    uid: u32,
) -> Result<Option<Vec<u8>>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let command = format!("UID FETCH {uid} (UID BODY.PEEK[])");
    let responses = timeout(OP_TIMEOUT * 3, checked_command(session, &command))
        .await
        .context("下载邮件超时")??;
    let mut reported_uid = false;
    for response in responses {
        if let ArchiveData::Message {
            uid: Some(found),
            raw,
            ..
        } = response
        {
            if found == uid {
                reported_uid = true;
                if let Some(raw) = raw {
                    return Ok(Some(raw));
                }
            }
        }
    }
    if reported_uid {
        bail!("服务器没有返回完整邮件原文");
    }
    if checked_search(session, uid, uid).await?.contains(&uid) {
        bail!("邮件仍存在，但服务器没有返回原文，请重新下载");
    }
    Ok(None)
}

/// 批量读取指定 UID 集合的大小、收件时间与（可选）信头，用于信头前置过滤与分批规划。
pub(crate) async fn checked_message_probes<T>(
    session: &mut Session<T>,
    uids: &[u32],
    include_header: bool,
) -> Result<HashMap<u32, MessageProbe>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    if uids.is_empty() {
        return Ok(HashMap::new());
    }
    let set = imap::uid_set(uids);
    let command = if include_header {
        format!("UID FETCH {set} (UID RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])")
    } else {
        format!("UID FETCH {set} (UID RFC822.SIZE INTERNALDATE)")
    };
    let responses = timeout(OP_TIMEOUT * 2, checked_command(session, &command))
        .await
        .context("读取邮件元数据超时")??;
    let wanted: std::collections::HashSet<u32> = uids.iter().copied().collect();
    let mut probes = HashMap::with_capacity(uids.len());
    for response in responses {
        if let ArchiveData::Message {
            uid: Some(uid),
            header,
            date,
            size,
            flags,
            ..
        } = response
        {
            if !wanted.contains(&uid) {
                continue;
            }
            let entry = probes.entry(uid).or_insert_with(MessageProbe::default);
            if let Some(size) = size {
                entry.size = Some(size);
            }
            if entry.date == 0 && date != 0 {
                entry.date = date;
            }
            if let Some(header) = header {
                entry.header = Some(header);
            }
            if let Some(flags) = flags {
                entry.flags = Some(flags);
            }
        }
    }
    Ok(probes)
}

/// 小邮件聚合批量拉取完整原文（要求调用方将单批总字节控制在合理范围内）。
pub(crate) async fn checked_raw_batch<T>(
    session: &mut Session<T>,
    uids: &[u32],
) -> Result<HashMap<u32, Vec<u8>>>
where
    T: AsyncRead + AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    if uids.is_empty() {
        return Ok(HashMap::new());
    }
    let set = imap::uid_set(uids);
    let command = format!("UID FETCH {set} (UID BODY.PEEK[])");
    let responses = timeout(OP_TIMEOUT * 3, checked_command(session, &command))
        .await
        .context("批量下载邮件超时")??;
    let wanted: std::collections::HashSet<u32> = uids.iter().copied().collect();
    let mut messages = HashMap::with_capacity(uids.len());
    let mut reported_without_raw = Vec::new();
    for response in responses {
        if let ArchiveData::Message {
            uid: Some(uid),
            raw,
            ..
        } = response
        {
            if !wanted.contains(&uid) {
                continue;
            }
            if let Some(bytes) = raw {
                messages.insert(uid, bytes);
            } else {
                reported_without_raw.push(uid);
            }
        }
    }
    for uid in reported_without_raw {
        if !messages.contains_key(&uid) {
            bail!("服务器没有返回完整邮件原文");
        }
    }
    Ok(messages)
}

/// 按已知大小自适应拉取单封原文：小邮件走单次命令，大邮件（> 512 KiB）走分片空闲超时拉取。
pub(crate) async fn checked_raw_message_sized<T>(
    session: &mut Session<T>,
    uid: u32,
    known_size: Option<u32>,
) -> Result<Option<Vec<u8>>>
where
    T: crate::lanes::Stream,
{
    if known_size.is_some_and(|size| size > LARGE_MESSAGE_THRESHOLD) {
        match crate::body_download::fetch_controlled(
            session,
            uid,
            true,
            None,
            None,
            |_, _, _, _| async { Ok(()) },
        )
        .await
        {
            Ok((raw, _)) => return Ok(Some(raw)),
            Err(error) if !connection_problem(&error) => {
                if !checked_search(session, uid, uid).await?.contains(&uid) {
                    return Ok(None);
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        }
    }
    checked_raw_message(session, uid).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_internal_date_keeps_ui_milliseconds() {
        let (_, response) = Response::parse(b"* 1 FETCH (UID 11 INTERNALDATE \"02-Jan-2025 03:04:05 +0000\" BODY[] {4}\r\nmail)\r\n").unwrap();
        match archive_data(&response).unwrap() {
            ArchiveData::Message { uid, date, raw, .. } => {
                assert_eq!(uid, Some(11));
                assert_eq!(date, 1_735_787_045_000);
                assert_eq!(raw.as_deref(), Some(b"mail".as_slice()));
            }
            _ => panic!("expected message response"),
        }
    }

    #[test]
    fn connection_problem_recognizes_proxy_transport_failures() {
        let unreachable = anyhow::Error::from(crate::proxy::ProxyError::Unreachable("down".into()));
        let connect_failed =
            anyhow::Error::from(crate::proxy::ProxyError::ConnectFailed("502".into()));
        let auth_failed = anyhow::Error::from(crate::proxy::ProxyError::AuthFailed("407".into()));
        assert!(connection_problem(&unreachable));
        assert!(connection_problem(&connect_failed));
        assert!(!connection_problem(&auth_failed));
    }

    #[test]
    fn archive_data_extracts_headers_and_flags() {
        let raw_resp = b"* 2 FETCH (UID 19 FLAGS (\\Seen \\Flagged) RFC822.SIZE 512 BODY[HEADER] {15}\r\nSubject: Hi\r\n\r\n)\r\n";
        let (_, response) = Response::parse(raw_resp).unwrap();
        match archive_data(&response).unwrap() {
            ArchiveData::Message {
                uid,
                header,
                size,
                flags,
                raw,
                ..
            } => {
                assert_eq!(uid, Some(19));
                assert_eq!(size, Some(512));
                assert_eq!(flags, Some((true, true)));
                assert_eq!(header.as_deref(), Some(b"Subject: Hi\r\n\r\n".as_slice()));
                assert!(raw.is_none());
            }
            _ => panic!("expected message response"),
        }
    }

    #[test]
    fn parse_internal_date_handles_space_padded_single_digit_day_and_zero_padded() {
        let space_padded = parse_internal_date(" 1-Dec-2026 09:41:00 +0800").unwrap();
        let zero_padded = parse_internal_date("01-Dec-2026 09:41:00 +0800").unwrap();
        assert_eq!(space_padded, zero_padded);
        assert!(space_padded > 0);
        assert!(parse_internal_date("not-a-date").is_none());
    }

    #[test]
    fn archive_data_parses_gmail_u64_ids_escaped_labels_modseq_and_status_cursors() {
        let fetch_wire = b"* 3 FETCH (UID 77 FLAGS (\\Seen) MODSEQ (987654321) X-GM-MSGID 1817492038471928374 X-GM-THRID 1817492038471900001 X-GM-LABELS (\\Inbox \"\\\\Important\" \"My \\\"Label\\\"\" \"&kc2JgQ-\") INTERNALDATE \" 1-Dec-2026 17:38:00 +0800\" BODY[HEADER] {15}\r\nSubject: Hi\r\n\r\n)\r\n";
        let (_, fetch_resp) = Response::parse(fetch_wire).unwrap();
        match archive_data(&fetch_resp).unwrap() {
            ArchiveData::Message {
                uid,
                flags,
                deleted,
                gm_msgid,
                gm_thrid,
                gm_labels,
                modseq,
                date,
                ..
            } => {
                assert_eq!(uid, Some(77));
                assert_eq!(flags, Some((true, false)));
                assert!(!deleted);
                assert_eq!(gm_msgid, Some(1_817_492_038_471_928_374));
                assert_eq!(gm_thrid, Some(1_817_492_038_471_900_001));
                assert_eq!(
                    gm_labels,
                    Some(vec![
                        "\\Inbox".to_string(),
                        "\\Important".to_string(),
                        "My \"Label\"".to_string(),
                        "&kc2JgQ-".to_string(),
                    ])
                );
                assert_eq!(modseq, Some(987_654_321));
                assert!(date > 0);
            }
            _ => panic!("expected message response"),
        }

        let status_wire = b"* STATUS \"[Gmail]/All Mail\" (MESSAGES 611 UIDVALIDITY 9 UIDNEXT 812 HIGHESTMODSEQ 4501)\r\n";
        let (_, status_resp) = Response::parse(status_wire).unwrap();
        match archive_data(&status_resp).unwrap() {
            ArchiveData::MailboxStatus {
                folder,
                messages,
                validity,
                uid_next,
                highest_modseq,
            } => {
                assert_eq!(folder, "[Gmail]/All Mail");
                assert_eq!(messages, Some(611));
                assert_eq!(validity, Some(9));
                assert_eq!(uid_next, Some(812));
                assert_eq!(highest_modseq, Some(4501));
            }
            _ => panic!("expected mailbox status"),
        }

        let (_, modseq_ok) = Response::parse(b"* OK [HIGHESTMODSEQ 4501] Predicted\r\n").unwrap();
        assert!(matches!(
            archive_data(&modseq_ok),
            Some(ArchiveData::HighestModSeq(4501))
        ));
    }
}
