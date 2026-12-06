//! Local snapshot reads deliberately have no IMAP or SMTP connection capability.
use super::*;
use crate::mail_ref::{MessageRef, namespace};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotMessage {
    pub message: MessageView,
    pub source: MessageRef,
    pub local_only: bool,
    pub read_marked: bool,
    pub snapshot_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gm_msgid: Option<String>,
}

/// A damaged local file must never become a successful online cache hit either.
pub(crate) fn validate_cached_body(raw: &[u8]) -> Result<()> {
    let fixed = crate::mime::fix_headers(raw);
    let parsed = mailbeacon_parser::MessageParser::default()
        .parse_headers(&fixed)
        .context("本地邮件文件损坏，请联网重新下载")?;
    if parsed.from().is_none() && parsed.subject().is_none() && parsed.message_id().is_none() {
        bail!("本地邮件文件损坏，请联网重新下载");
    }
    Ok(())
}

pub async fn read_snapshot(
    index: &search_index::SearchIndex,
    cache: &Mutex<BodyCache>,
    source: &MessageRef,
    current_epoch: u64,
) -> Result<SnapshotMessage> {
    source.validate()?;
    if source.receive_epoch != current_epoch {
        bail!("该邮件来自更换收信服务器前的旧账户快照，请重新选择当前邮箱邮件");
    }
    let (snapshot_at, full) = index.snapshot_reference(source)?;
    let storage = namespace(&source.account_id, source.receive_epoch);
    let key = (
        storage.clone(),
        source.folder.clone(),
        source.uid_validity,
        source.uid,
    );
    let mut found = cached_body(cache, &key).await;
    if found.is_none()
        && let Ok(siblings) = index.sibling_sources_by_gm_msgid(source)
    {
        for sib in siblings {
            let sib_key = (storage.clone(), sib.folder, sib.uid_validity, sib.uid);
            if let Some(hit) = cached_body(cache, &sib_key).await {
                found = Some(hit);
                break;
            }
        }
    }
    let Some((raw, date)) = found else {
        bail!(if full {
            "此邮件的本地正文已清理或归档目录不在线；联网后可重新下载"
        } else {
            "本机只有邮件摘要，尚未保存完整正文；联网后打开邮件即可下载"
        });
    };
    validate_cached_body(&raw)?;
    let mut message =
        imap::parse_message(&raw, date).context("本地邮件文件损坏，请联网重新下载")?;
    // Disk/archive reads can yield while synchronization replaces the folder's
    // generation. Do not publish bytes whose snapshot identity has since expired.
    index.snapshot_reference(source)?;
    let gm_msgid = index.snapshot_summary(source).ok().and_then(|s| s.gm_msgid);
    message.uid_validity = Some(source.uid_validity);
    // Offline reading never asks for or sends an MDN receipt.
    message.receipt_to = None;
    Ok(SnapshotMessage {
        message,
        source: source.clone(),
        local_only: true,
        read_marked: false,
        snapshot_at,
        sync_error: None,
        flags_revision: None,
        gm_msgid,
    })
}
