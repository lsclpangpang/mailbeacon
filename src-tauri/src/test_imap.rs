//! 测试用的内存 IMAP 服务器：支持 LOGIN、CAPABILITY、SELECT、APPEND（含字面量）、
//! UID SEARCH（ALL、UNDELETED、UNSEEN、FLAGGED、HEADER、FROM、TO、SUBJECT、TEXT、CHARSET、OR，搜索词可用字面量）、UID STORE、UID EXPUNGE、UID FETCH（含 N:M、N:* 范围）、
//! UID FETCH (UID RFC822.SIZE [INTERNALDATE])、UID MOVE / UID COPY、STATUS 和 LOGOUT，
//! 并记录收到的每条命令，便于断言协议行为。

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};

#[derive(Clone, Debug)]
pub struct StoredMessage {
    pub uid: u32,
    pub raw: Vec<u8>,
    pub flags: Vec<String>,
    pub gm_msgid: Option<u64>,
    pub gm_thrid: Option<u64>,
    pub gm_labels: Vec<String>,
    pub modseq: u64,
}

#[derive(Default)]
pub struct Mailbox {
    pub name: String,
    pub validity: u32,
    pub next_uid: u32,
    pub highest_modseq: u64,
    pub attrs: Vec<String>,
    pub messages: Vec<StoredMessage>,
}

#[derive(Default)]
pub struct ServerState {
    pub mailboxes: Vec<Mailbox>,
    pub capabilities: String,
    pub commands: Vec<String>,
    /// 以这些前缀开头的命令回 NO，用于模拟服务器故障
    pub fail: Vec<String>,
    /// 收到以这些前缀开头的命令时直接断开连接，模拟网络故障
    pub disconnect: Vec<String>,
    /// 在 MOVE/COPY 到达时模拟其他客户端刚刚移走目标 UID。
    pub vanish_before_move: bool,
    /// 模拟支持 UIDPLUS 但未返回目标映射。
    pub omit_copyuid: bool,
    /// 模拟慢服务器：一次 UID FETCH 超过这么多封就一直不回（客户端只能等到超时）
    pub stall_fetch_over: Option<usize>,
    /// 模拟拿不到正文的邮件：取这些 UID 的正文时一直不回
    pub stall_bodies: Vec<u32>,
    /// Pause one already-snapshotted reply to reproduce a concurrent mailbox mutation.
    pub pause_reply: Option<(
        String,
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    /// Simulate a LIST-STATUS server that rejects RFC 6154 `SPECIAL-USE` in `RETURN (...)`.
    pub reject_special_use_return: bool,
}

pub type Shared = Arc<Mutex<ServerState>>;

pub fn state(capabilities: &str, mailboxes: &[(&str, u32)]) -> Shared {
    Arc::new(Mutex::new(ServerState {
        mailboxes: mailboxes
            .iter()
            .map(|(name, validity)| Mailbox {
                name: name.to_string(),
                validity: *validity,
                next_uid: 1,
                highest_modseq: 1,
                attrs: Vec::new(),
                messages: Vec::new(),
            })
            .collect(),
        capabilities: capabilities.to_string(),
        commands: Vec::new(),
        fail: Vec::new(),
        disconnect: Vec::new(),
        vanish_before_move: false,
        omit_copyuid: false,
        stall_fetch_over: None,
        stall_bodies: Vec::new(),
        pause_reply: None,
        reject_special_use_return: false,
    }))
}

impl ServerState {
    pub fn mailbox(&mut self, name: &str) -> &mut Mailbox {
        self.mailboxes
            .iter_mut()
            .find(|m| m.name == name)
            .expect("测试邮箱存在")
    }

    pub fn add(&mut self, mailbox: &str, raw: &str, flags: &[&str]) -> u32 {
        let mb = self.mailbox(mailbox);
        let uid = mb.next_uid;
        mb.next_uid += 1;
        mb.highest_modseq += 1;
        let modseq = mb.highest_modseq;
        mb.messages.push(StoredMessage {
            uid,
            raw: raw.as_bytes().to_vec(),
            flags: flags.iter().map(|f| f.to_string()).collect(),
            gm_msgid: None,
            gm_thrid: None,
            gm_labels: Vec::new(),
            modseq,
        });
        uid
    }

    pub fn add_gmail(
        &mut self,
        mailbox: &str,
        raw: &str,
        flags: &[&str],
        gm_msgid: u64,
        gm_thrid: u64,
        labels: &[&str],
    ) -> u32 {
        let mb = self.mailbox(mailbox);
        let uid = mb.next_uid;
        mb.next_uid += 1;
        mb.highest_modseq += 1;
        let modseq = mb.highest_modseq;
        mb.messages.push(StoredMessage {
            uid,
            raw: raw.as_bytes().to_vec(),
            flags: flags.iter().map(|f| f.to_string()).collect(),
            gm_msgid: Some(gm_msgid),
            gm_thrid: Some(gm_thrid),
            gm_labels: labels
                .iter()
                .map(|l| crate::imap::normalize_gmail_label(l))
                .collect(),
            modseq,
        });
        uid
    }

    pub fn set_mailbox_attrs(&mut self, mailbox: &str, attrs: &[&str]) {
        let mb = self.mailbox(mailbox);
        mb.attrs = attrs.iter().map(|a| a.to_string()).collect();
    }
}

async fn pause_reply(state: &Shared, command: &str) {
    let pause = {
        let mut state = state.lock().unwrap();
        if state
            .pause_reply
            .as_ref()
            .is_some_and(|(prefix, _, _)| command.starts_with(prefix))
        {
            state.pause_reply.take()
        } else {
            None
        }
    };
    if let Some((_, ready, resume)) = pause {
        let _ = ready.send(());
        let _ = resume.await;
    }
}

fn header_value(raw: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let head = text.split("\r\n\r\n").next().unwrap_or("");
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

/// 解析 UID 集合，`*` 按 `max`（邮箱里最大的 UID）处理。
fn uid_set_in(set: &str, max: u32) -> Vec<u32> {
    let bound = |v: &str| if v == "*" { Some(max) } else { v.parse().ok() };
    set.split(',')
        .flat_map(|part| match part.split_once(':') {
            Some((a, b)) => match (bound(a), bound(b)) {
                (Some(a), Some(b)) => (a.min(b)..=a.max(b)).collect(),
                _ => Vec::new(),
            },
            None => bound(part).into_iter().collect(),
        })
        .collect()
}

fn uid_set(set: &str) -> Vec<u32> {
    uid_set_in(set, 0)
}

/// 把 SEARCH 条件拆成词；引号里的内容是一个词。
fn search_tokens(query: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut chars = query.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut word = String::new();
            loop {
                match chars.next()? {
                    '\\' => word.push(chars.next()?),
                    '"' => break,
                    c => word.push(c),
                }
            }
            out.push(format!("\"{word}"));
        } else {
            let mut word = String::new();
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                word.push(c);
                chars.next();
            }
            out.push(word);
        }
    }
    Some(out)
}

fn has_cap(caps: &str, cap: &str) -> bool {
    caps.split_whitespace().any(|c| c.eq_ignore_ascii_case(cap))
}

fn parse_paren_tokens(input: &str) -> Vec<String> {
    let inner = input
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(inner, _)| inner)
        .unwrap_or("");
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut word = String::new();
            while let Some(ch) = chars.next() {
                match ch {
                    '\\' => {
                        if let Some(esc) = chars.next() {
                            word.push(esc);
                        }
                    }
                    '"' => break,
                    other => word.push(other),
                }
            }
            out.push(word);
        } else {
            let mut word = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                word.push(ch);
                chars.next();
            }
            out.push(word);
        }
    }
    out
}

fn format_gmail_wire_labels(labels: &[String]) -> String {
    labels
        .iter()
        .map(|l| {
            // 模拟真实 Gmail：`\Inbox` / `\Starred` 可不带引号，`\Important` 及含空格/非标准标签带引号并转义 `\`
            if matches!(l.as_str(), "\\Inbox" | "\\Starred") {
                l.clone()
            } else {
                format!("\"{}\"", l.replace('\\', "\\\\").replace('"', "\\\""))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_changed_since(upper: &str) -> Option<u64> {
    let idx = upper.find("CHANGEDSINCE")?;
    let rest = &upper[idx + "CHANGEDSINCE".len()..];
    rest.trim_start()
        .trim_end_matches(')')
        .split_whitespace()
        .next()?
        .trim_end_matches(')')
        .parse()
        .ok()
}

fn format_status_items(
    mb: &Mailbox,
    requested: &[String],
    condstore: bool,
) -> Result<String, &'static str> {
    if requested.is_empty() {
        return Ok(format!(
            "UIDNEXT {} UIDVALIDITY {}",
            mb.next_uid, mb.validity
        ));
    }
    let mut parts = Vec::new();
    for item in requested {
        match item.to_ascii_uppercase().as_str() {
            "MESSAGES" => parts.push(format!("MESSAGES {}", mb.messages.len())),
            "UNSEEN" => {
                let unseen = mb
                    .messages
                    .iter()
                    .filter(|m| {
                        !m.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen"))
                            && !m.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted"))
                    })
                    .count();
                parts.push(format!("UNSEEN {unseen}"));
            }
            "UIDNEXT" => parts.push(format!("UIDNEXT {}", mb.next_uid)),
            "UIDVALIDITY" => parts.push(format!("UIDVALIDITY {}", mb.validity)),
            "HIGHESTMODSEQ" => {
                if !condstore {
                    return Err("HIGHESTMODSEQ requires CONDSTORE");
                }
                parts.push(format!("HIGHESTMODSEQ {}", mb.highest_modseq.max(1)));
            }
            _ => return Err("unsupported STATUS attribute"),
        }
    }
    Ok(parts.join(" "))
}

/// 只支持测试用到的条件：ALL、UNDELETED、UNSEEN、FLAGGED、UID 集合、HEADER 名字 值、FROM/TO/SUBJECT/TEXT 值、CHARSET、OR a b。
/// 不认识的条件返回 None（服务器回 BAD），免得测试误以为服务器支持。
fn search_matches(
    tokens: &[String],
    pos: &mut usize,
    m: &StoredMessage,
    max_uid: u32,
) -> Option<bool> {
    let has = |flag: &str| m.flags.iter().any(|f| f == flag);
    let word = tokens.get(*pos)?.to_ascii_uppercase();
    *pos += 1;
    Some(match word.as_str() {
        "ALL" => true,
        "UNDELETED" => !has("\\Deleted"),
        "UNSEEN" => !has("\\Seen"),
        "FLAGGED" => has("\\Flagged"),
        "UID" => {
            let set = tokens.get(*pos)?;
            *pos += 1;
            uid_set_in(set, max_uid).contains(&m.uid)
        }
        "OR" => {
            let a = search_matches(tokens, pos, m, max_uid)?;
            let b = search_matches(tokens, pos, m, max_uid)?;
            a || b
        }
        "CHARSET" => {
            // 测试数据都是 UTF-8，只认这一种
            if !tokens.get(*pos)?.eq_ignore_ascii_case("UTF-8") {
                return None;
            }
            *pos += 1;
            true
        }
        "FROM" | "TO" | "SUBJECT" => {
            let value = tokens.get(*pos)?.trim_start_matches('"').to_lowercase();
            *pos += 1;
            header_value(&m.raw, &word).is_some_and(|v| v.to_lowercase().contains(&value))
        }
        "TEXT" => {
            let value = tokens.get(*pos)?.trim_start_matches('"').to_lowercase();
            *pos += 1;
            String::from_utf8_lossy(&m.raw)
                .to_lowercase()
                .contains(&value)
        }
        "HEADER" => {
            let name = tokens.get(*pos)?.clone();
            let value = tokens.get(*pos + 1)?.trim_start_matches('"').to_lowercase();
            *pos += 2;
            header_value(&m.raw, &name).is_some_and(|v| v.to_lowercase().contains(&value))
        }
        _ => return None,
    })
}

/// 启动服务器，返回已登录的会话。
pub async fn session(state: Shared) -> async_imap::Session<DuplexStream> {
    let (client, server) = tokio::io::duplex(1 << 20);
    tokio::spawn(serve(server, state));
    let mut client = async_imap::Client::new(client);
    client.read_response().await.unwrap();
    client
        .login("test", "pw")
        .await
        .map_err(|(e, _)| e)
        .unwrap()
}

async fn serve(stream: DuplexStream, state: Shared) {
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader);
    writer.write_all(b"* OK test server\r\n").await.unwrap();
    let mut selected: Option<String> = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let mut trimmed = line.trim_end().to_string();
        // 搜索词可以用字面量（{N}）发送：先回 "+"，读 N 个字节再接着读这一行剩下的部分。
        // 像严格的服务器（如网易 Coremail）一样，引号字符串里出现非 ASCII 字符直接回 BAD，
        // 因为 RFC 3501 规定引号字符串只能是 7 位字符。字面量内容拼回去时转成引号字符串。
        if trimmed.to_ascii_uppercase().contains(" UID SEARCH ") {
            let mut assembled = String::new();
            let mut eight_bit_quoted = false;
            loop {
                let size = trimmed
                    .strip_suffix('}')
                    .and_then(|t| t.rsplit_once('{'))
                    .and_then(|(head, n)| n.parse::<usize>().ok().map(|n| (head.to_string(), n)));
                let Some((head, size)) = size else {
                    eight_bit_quoted |= !trimmed.is_ascii();
                    assembled.push_str(&trimmed);
                    break;
                };
                eight_bit_quoted |= !head.is_ascii();
                assembled.push_str(&head);
                writer.write_all(b"+ go ahead\r\n").await.unwrap();
                let mut literal = vec![0u8; size];
                reader.read_exact(&mut literal).await.unwrap();
                let literal = String::from_utf8_lossy(&literal);
                assembled.push_str(&format!(
                    "\"{}\"",
                    literal.replace('\\', "\\\\").replace('"', "\\\"")
                ));
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                trimmed = line.trim_end().to_string();
            }
            if eight_bit_quoted {
                let tag = assembled.split(' ').next().unwrap_or("*").to_string();
                state.lock().unwrap().commands.push(assembled);
                writer
                    .write_all(
                        format!("{tag} BAD 8-bit characters in quoted string\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
                continue;
            }
            trimmed = assembled;
        }
        let Some((tag, command)) = trimmed.split_once(' ') else {
            continue;
        };
        let (tag, command) = (tag.to_string(), command.to_string());
        state.lock().unwrap().commands.push(command.clone());
        let upper = command.to_ascii_uppercase();
        let failing = state
            .lock()
            .unwrap()
            .fail
            .iter()
            .any(|prefix| upper.starts_with(&prefix.to_ascii_uppercase()));
        if state
            .lock()
            .unwrap()
            .disconnect
            .iter()
            .any(|prefix| upper.starts_with(&prefix.to_ascii_uppercase()))
        {
            return;
        }
        let reply = if failing && !upper.starts_with("APPEND") {
            format!("{tag} NO simulated failure\r\n")
        } else if upper.starts_with("LOGIN") {
            format!("{tag} OK logged in\r\n")
        } else if upper == "CAPABILITY" {
            let caps = state.lock().unwrap().capabilities.clone();
            format!("* CAPABILITY IMAP4rev1 {caps}\r\n{tag} OK done\r\n")
        } else if upper.starts_with("LIST ") {
            let st = state.lock().unwrap();
            let condstore = has_cap(&st.capabilities, "CONDSTORE");
            let list_status = has_cap(&st.capabilities, "LIST-STATUS");
            let is_extended_list = upper.contains(" RETURN (");
            let is_return_status = is_extended_list && upper.contains("STATUS (");
            let is_return_special_use = is_extended_list && upper.contains("SPECIAL-USE");
            if is_return_status && !list_status {
                format!("{tag} BAD LIST-STATUS not supported\r\n")
            } else if is_return_special_use && st.reject_special_use_return {
                format!("{tag} BAD SPECIAL-USE return option not supported\r\n")
            } else {
                let status_items = if is_return_status {
                    command
                        .to_ascii_uppercase()
                        .find("STATUS")
                        .map(|idx| parse_paren_tokens(&command[idx..]))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                if is_return_status
                    && status_items
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case("HIGHESTMODSEQ"))
                    && !condstore
                {
                    format!("{tag} BAD HIGHESTMODSEQ requires CONDSTORE\r\n")
                } else {
                    let mut reply = String::new();
                    for mailbox in &st.mailboxes {
                        let name = mailbox.name.replace('\\', "\\\\").replace('"', "\\\"");
                        // RFC 6154 §5.2: extended LIST omits special-use attributes unless
                        // `SPECIAL-USE` is explicitly requested in `RETURN (...)`.
                        let attrs = mailbox
                            .attrs
                            .iter()
                            .filter(|a| {
                                !is_extended_list
                                    || is_return_special_use
                                    || !matches!(
                                        a.to_ascii_lowercase().as_str(),
                                        "\\all"
                                            | "\\archive"
                                            | "\\drafts"
                                            | "\\flagged"
                                            | "\\important"
                                            | "\\junk"
                                            | "\\sent"
                                            | "\\trash"
                                    )
                            })
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ");
                        reply.push_str(&format!("* LIST ({attrs}) \"/\" \"{name}\"\r\n"));
                        if is_return_status
                            && !mailbox
                                .attrs
                                .iter()
                                .any(|a| a.eq_ignore_ascii_case("\\Noselect"))
                            && let Ok(st_line) =
                                format_status_items(mailbox, &status_items, condstore)
                        {
                            reply.push_str(&format!("* STATUS \"{name}\" ({st_line})\r\n"));
                        }
                    }
                    reply.push_str(&format!("{tag} OK listed\r\n"));
                    reply
                }
            }
        } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
            let name = command
                .split_once(' ')
                .map(|(_, n)| {
                    n.trim_matches('"')
                        .replace("\\\"", "\"")
                        .replace("\\\\", "\\")
                })
                .unwrap_or_default();
            let mut st = state.lock().unwrap();
            let condstore = has_cap(&st.capabilities, "CONDSTORE");
            match st.mailboxes.iter().find(|m| m.name == name) {
                Some(mb) => {
                    let modseq_line = if condstore {
                        format!("* OK [HIGHESTMODSEQ {}] ok\r\n", mb.highest_modseq.max(1))
                    } else {
                        String::new()
                    };
                    let reply = format!(
                        "* {} EXISTS\r\n* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {}] ok\r\n{modseq_line}{tag} OK [READ-WRITE] selected\r\n",
                        mb.messages.len(),
                        mb.validity,
                        mb.next_uid
                    );
                    selected = Some(name);
                    reply
                }
                None => {
                    st.commands.push(format!("(no mailbox {name})"));
                    format!("{tag} NO no such mailbox\r\n")
                }
            }
        } else if upper.starts_with("APPEND") {
            // APPEND "name" (flags) {N}
            let name = command
                .split('"')
                .nth(1)
                .map(str::to_string)
                .unwrap_or_default();
            let flags: Vec<String> = command
                .split_once('(')
                .and_then(|(_, rest)| rest.split_once(')'))
                .map(|(f, _)| f.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default();
            let size: usize = command
                .rsplit_once('{')
                .and_then(|(_, n)| n.trim_end_matches('}').trim_end_matches('+').parse().ok())
                .unwrap_or(0);
            writer.write_all(b"+ go ahead\r\n").await.unwrap();
            let mut raw = vec![0u8; size];
            reader.read_exact(&mut raw).await.unwrap();
            let mut end = String::new();
            reader.read_line(&mut end).await.unwrap();
            let mut st = state.lock().unwrap();
            let caps = st.capabilities.clone();
            let mb = st.mailbox(&name);
            let uid = mb.next_uid;
            mb.next_uid += 1;
            mb.highest_modseq += 1;
            let modseq = mb.highest_modseq;
            mb.messages.push(StoredMessage {
                uid,
                raw,
                flags,
                gm_msgid: None,
                gm_thrid: None,
                gm_labels: Vec::new(),
                modseq,
            });
            if caps.contains("UIDPLUS") {
                format!("{tag} OK [APPENDUID {} {uid}] appended\r\n", mb.validity)
            } else {
                format!("{tag} OK appended\r\n")
            }
        } else if upper.starts_with("UID SEARCH") {
            let mut st = state.lock().unwrap();
            let name = selected.clone().unwrap_or_default();
            let mb = st.mailbox(&name);
            let max_uid = mb.messages.iter().map(|m| m.uid).max().unwrap_or(0);
            let query = command["UID SEARCH".len()..].trim().to_string();
            match search_tokens(&query).and_then(|tokens| {
                let mut uids = Vec::new();
                for m in &mb.messages {
                    let mut pos = 0;
                    let mut all = true;
                    while pos < tokens.len() {
                        all &= search_matches(&tokens, &mut pos, m, max_uid)?;
                    }
                    if all {
                        uids.push(m.uid);
                    }
                }
                Some(uids)
            }) {
                Some(uids) => {
                    let list = uids
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(" ");
                    format!("* SEARCH {list}\r\n{tag} OK searched\r\n")
                }
                None => format!("{tag} BAD unsupported search criteria\r\n"),
            }
        } else if upper.starts_with("UID STORE") {
            let parts: Vec<&str> = command.split_whitespace().collect();
            let op = parts.get(3).copied().unwrap_or("");
            let op_upper = op.to_ascii_uppercase();
            let mut st = state.lock().unwrap();
            if op_upper.contains("X-GM-LABELS") && !has_cap(&st.capabilities, "X-GM-EXT-1") {
                format!("{tag} BAD X-GM-EXT-1 not supported\r\n")
            } else {
                let name = selected.clone().unwrap_or_default();
                let mb = st.mailbox(&name);
                let max = mb.messages.iter().map(|m| m.uid).max().unwrap_or(0);
                let set = uid_set_in(parts.get(2).copied().unwrap_or(""), max);
                let items = parse_paren_tokens(&command);
                if op_upper.contains("X-GM-LABELS") {
                    for m in mb.messages.iter_mut().filter(|m| set.contains(&m.uid)) {
                        for raw_label in &items {
                            let label = crate::imap::normalize_gmail_label(raw_label);
                            if op_upper.starts_with('-') {
                                m.gm_labels.retain(|old| old != &label);
                                if label == "\\Starred" {
                                    m.flags.retain(|old| !old.eq_ignore_ascii_case("\\Flagged"));
                                }
                            } else {
                                if !m.gm_labels.contains(&label) {
                                    m.gm_labels.push(label.clone());
                                }
                                if label == "\\Starred"
                                    && !m.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Flagged"))
                                {
                                    m.flags.push("\\Flagged".into());
                                }
                            }
                        }
                        mb.highest_modseq += 1;
                        m.modseq = mb.highest_modseq;
                    }
                } else {
                    for m in mb.messages.iter_mut().filter(|m| set.contains(&m.uid)) {
                        for f in &items {
                            if op_upper.starts_with('-') {
                                m.flags.retain(|old| !old.eq_ignore_ascii_case(f));
                                if m.gm_msgid.is_some() && f.eq_ignore_ascii_case("\\Flagged") {
                                    m.gm_labels.retain(|l| l != "\\Starred");
                                }
                            } else {
                                if !m.flags.iter().any(|old| old.eq_ignore_ascii_case(f)) {
                                    m.flags.push(f.clone());
                                }
                                if m.gm_msgid.is_some()
                                    && f.eq_ignore_ascii_case("\\Flagged")
                                    && !m.gm_labels.iter().any(|l| l == "\\Starred")
                                {
                                    m.gm_labels.push("\\Starred".into());
                                }
                            }
                        }
                        mb.highest_modseq += 1;
                        m.modseq = mb.highest_modseq;
                    }
                }
                format!("{tag} OK stored\r\n")
            }
        } else if upper.starts_with("UID MOVE") || upper.starts_with("UID COPY") {
            // UID MOVE|COPY set "target"
            let set = uid_set(command.split_whitespace().nth(2).unwrap_or(""));
            let target = command.split('"').nth(1).unwrap_or_default().to_string();
            let moving = upper.starts_with("UID MOVE");
            let mut st = state.lock().unwrap();
            let caps = st.capabilities.clone();
            let omit_copyuid = st.omit_copyuid;
            if st.vanish_before_move {
                let name = selected.clone().unwrap_or_default();
                let src = st.mailbox(&name);
                src.messages.retain(|m| !set.contains(&m.uid));
                src.highest_modseq += 1;
            }
            if moving && !has_cap(&caps, "MOVE") {
                format!("{tag} BAD MOVE not supported\r\n")
            } else if !st.mailboxes.iter().any(|m| m.name == target) {
                format!("{tag} NO [TRYCREATE] no such mailbox\r\n")
            } else {
                let name = selected.clone().unwrap_or_default();
                let picked: Vec<StoredMessage> = st
                    .mailbox(&name)
                    .messages
                    .iter()
                    .filter(|m| set.contains(&m.uid))
                    .cloned()
                    .collect();
                if moving {
                    let src = st.mailbox(&name);
                    src.messages.retain(|m| !set.contains(&m.uid));
                    src.highest_modseq += 1;
                }
                let dest = st.mailbox(&target);
                let copied_from = picked.iter().map(|m| m.uid.to_string()).collect::<Vec<_>>();
                let mut copied_to = Vec::new();
                for mut m in picked {
                    m.uid = dest.next_uid;
                    copied_to.push(m.uid.to_string());
                    dest.next_uid += 1;
                    dest.highest_modseq += 1;
                    m.modseq = dest.highest_modseq;
                    dest.messages.push(m);
                }
                if has_cap(&caps, "UIDPLUS") && !copied_from.is_empty() && !omit_copyuid {
                    format!(
                        "{tag} OK [COPYUID {} {} {}] done\r\n",
                        dest.validity,
                        copied_from.join(","),
                        copied_to.join(",")
                    )
                } else {
                    format!("{tag} OK done\r\n")
                }
            }
        } else if upper.starts_with("UID EXPUNGE") {
            let set = uid_set(command.split_whitespace().nth(2).unwrap_or(""));
            let mut st = state.lock().unwrap();
            let name = selected.clone().unwrap_or_default();
            let mb = st.mailbox(&name);
            mb.messages
                .retain(|m| !(set.contains(&m.uid) && m.flags.iter().any(|f| f == "\\Deleted")));
            mb.highest_modseq += 1;
            format!("{tag} OK expunged\r\n")
        } else if upper.starts_with("STATUS") {
            let rest = command["STATUS".len()..].trim();
            let name = if let Some(stripped) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = stripped.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            if let Some(esc) = chars.next() {
                                out.push(esc);
                            }
                        }
                        '"' => break,
                        other => out.push(other),
                    }
                }
                out
            } else {
                rest.split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            };
            let requested = parse_paren_tokens(&command);
            let st = state.lock().unwrap();
            let condstore = has_cap(&st.capabilities, "CONDSTORE");
            match st.mailboxes.iter().find(|m| m.name == name) {
                Some(mb) => match format_status_items(mb, &requested, condstore) {
                    Ok(items) => {
                        let quoted_name = name.replace('\\', "\\\\").replace('"', "\\\"");
                        format!("* STATUS \"{quoted_name}\" ({items})\r\n{tag} OK status\r\n")
                    }
                    Err(reason) => format!("{tag} BAD {reason}\r\n"),
                },
                None => format!("{tag} NO no such mailbox\r\n"),
            }
        } else if upper.starts_with("UID FETCH")
            && (upper.contains("X-GM-MSGID")
                || upper.contains("X-GM-THRID")
                || upper.contains("X-GM-LABELS"))
            && !has_cap(&state.lock().unwrap().capabilities, "X-GM-EXT-1")
        {
            format!("{tag} BAD X-GM-EXT-1 not supported\r\n")
        } else if upper.starts_with("UID FETCH")
            && (upper.contains("MODSEQ") || upper.contains("CHANGEDSINCE"))
            && !has_cap(&state.lock().unwrap().capabilities, "CONDSTORE")
        {
            format!("{tag} BAD CONDSTORE not supported\r\n")
        } else if upper.starts_with("UID FETCH")
            && upper.contains("RFC822.SIZE")
            && !upper.contains("BODY")
        {
            // 只问大小：UID FETCH set (UID RFC822.SIZE)
            let mut st = state.lock().unwrap();
            let name = selected.clone().unwrap_or_default();
            let mb = st.mailbox(&name);
            let max = mb.messages.iter().map(|m| m.uid).max().unwrap_or(0);
            let set = uid_set_in(command.split_whitespace().nth(2).unwrap_or(""), max);
            let mut out = String::new();
            let with_date = upper.contains("INTERNALDATE");
            for (i, m) in mb.messages.iter().enumerate() {
                if set.contains(&m.uid) {
                    let date = if with_date {
                        format!(
                            " INTERNALDATE \"{}\"",
                            header_value(&m.raw, "X-Internal-Date")
                                .unwrap_or_else(|| "01-Jan-2026 00:00:00 +0000".into())
                        )
                    } else {
                        String::new()
                    };
                    out.push_str(&format!(
                        "* {} FETCH (UID {} RFC822.SIZE {}{date})\r\n",
                        i + 1,
                        m.uid,
                        m.raw.len()
                    ));
                }
            }
            format!("{out}{tag} OK fetched\r\n")
        } else if upper.starts_with("UID FETCH")
            && upper.contains("FLAGS")
            && !upper.contains("BODY")
        {
            // 只问标记：UID FETCH set (UID FLAGS [X-GM-MSGID X-GM-LABELS MODSEQ]) [(CHANGEDSINCE n)]
            let mut st = state.lock().unwrap();
            let name = selected.clone().unwrap_or_default();
            let mb = st.mailbox(&name);
            let max = mb.messages.iter().map(|m| m.uid).max().unwrap_or(0);
            let set = uid_set_in(command.split_whitespace().nth(2).unwrap_or(""), max);
            let changed_since = parse_changed_since(&upper);
            let want_gm_msgid = upper.contains("X-GM-MSGID");
            let want_gm_thrid = upper.contains("X-GM-THRID");
            let want_gm_labels = upper.contains("X-GM-LABELS");
            let want_modseq = upper.contains("MODSEQ");
            let mut out = String::new();
            for (i, m) in mb.messages.iter().enumerate() {
                if !set.contains(&m.uid) {
                    continue;
                }
                if changed_since.is_some_and(|since| m.modseq <= since) {
                    continue;
                }
                let mut extra = String::new();
                if want_gm_msgid && let Some(id) = m.gm_msgid {
                    extra.push_str(&format!(" X-GM-MSGID {id}"));
                }
                if want_gm_thrid && let Some(tid) = m.gm_thrid {
                    extra.push_str(&format!(" X-GM-THRID {tid}"));
                }
                if want_gm_labels && m.gm_msgid.is_some() {
                    extra.push_str(&format!(
                        " X-GM-LABELS ({})",
                        format_gmail_wire_labels(&m.gm_labels)
                    ));
                }
                if want_modseq {
                    extra.push_str(&format!(" MODSEQ ({})", m.modseq.max(1)));
                }
                out.push_str(&format!(
                    "* {} FETCH (UID {} FLAGS ({}){extra})\r\n",
                    i + 1,
                    m.uid,
                    m.flags.join(" ")
                ));
            }
            format!("{out}{tag} OK fetched\r\n")
        } else if upper.starts_with("UID FETCH") {
            let header_only =
                upper.contains("BODY.PEEK[HEADER]") || upper.contains("BODY.PEEK[HEADER.FIELDS");
            let want_gm_msgid = upper.contains("X-GM-MSGID");
            let want_gm_thrid = upper.contains("X-GM-THRID");
            let want_gm_labels = upper.contains("X-GM-LABELS");
            let want_modseq = upper.contains("MODSEQ");
            let changed_since = parse_changed_since(&upper);
            let out = {
                let mut st = state.lock().unwrap();
                let name = selected.clone().unwrap_or_default();
                // RFC 3501：N:* 在没有更大 UID 时也至少返回最后一封
                let max = st
                    .mailbox(&name)
                    .messages
                    .iter()
                    .map(|m| m.uid)
                    .max()
                    .unwrap_or(0);
                let set = uid_set_in(command.split_whitespace().nth(2).unwrap_or(""), max);
                let wanted = st
                    .mailbox(&name)
                    .messages
                    .iter()
                    .filter(|m| set.contains(&m.uid))
                    .count();
                let stall = st.stall_fetch_over.is_some_and(|n| wanted > n)
                    || (!header_only && st.stall_bodies.iter().any(|uid| set.contains(uid)));
                if stall {
                    None
                } else {
                    let mut out = Vec::new();
                    for (i, m) in st.mailbox(&name).messages.iter().enumerate() {
                        if !set.contains(&m.uid) {
                            continue;
                        }
                        if changed_since.is_some_and(|since| m.modseq <= since) {
                            continue;
                        }
                        let mut extra = String::new();
                        if want_gm_msgid && let Some(id) = m.gm_msgid {
                            extra.push_str(&format!(" X-GM-MSGID {id}"));
                        }
                        if want_gm_thrid && let Some(tid) = m.gm_thrid {
                            extra.push_str(&format!(" X-GM-THRID {tid}"));
                        }
                        if want_gm_labels && m.gm_msgid.is_some() {
                            extra.push_str(&format!(
                                " X-GM-LABELS ({})",
                                format_gmail_wire_labels(&m.gm_labels)
                            ));
                        }
                        if want_modseq {
                            extra.push_str(&format!(" MODSEQ ({})", m.modseq.max(1)));
                        }
                        let body: Vec<u8> = if header_only {
                            let text = String::from_utf8_lossy(&m.raw);
                            let head = text.split("\r\n\r\n").next().unwrap_or("");
                            format!("{head}\r\n\r\n").into_bytes()
                        } else {
                            m.raw.clone()
                        };
                        out.extend_from_slice(
                            format!(
                                "* {} FETCH (UID {} FLAGS ({}) INTERNALDATE \"{}\"{extra} {} {{{}}}\r\n",
                                i + 1,
                                m.uid,
                                m.flags.join(" "),
                                // 测试可以用 X-Internal-Date 头指定服务器收件时间
                                header_value(&m.raw, "X-Internal-Date")
                                    .unwrap_or_else(|| "01-Jan-2026 00:00:00 +0000".into()),
                                if header_only {
                                    "BODY[HEADER]"
                                } else {
                                    "BODY[]"
                                },
                                body.len()
                            )
                            .as_bytes(),
                        );
                        out.extend_from_slice(&body);
                        out.extend_from_slice(b")\r\n");
                    }
                    out.extend_from_slice(format!("{tag} OK fetched\r\n").as_bytes());
                    Some(out)
                }
            };
            let Some(out) = out else {
                // 不回也不断开：客户端只能靠自己的超时发现
                std::future::pending::<()>().await;
                unreachable!()
            };
            pause_reply(&state, &command).await;
            writer.write_all(&out).await.unwrap();
            continue;
        } else if upper == "LOGOUT" {
            let _ = writer
                .write_all(format!("* BYE\r\n{tag} OK bye\r\n").as_bytes())
                .await;
            return;
        } else if upper == "NOOP" {
            format!("{tag} OK noop\r\n")
        } else {
            format!("{tag} BAD unsupported in test server\r\n")
        };
        pause_reply(&state, &command).await;
        if writer.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}
