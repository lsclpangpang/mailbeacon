//! 定时发送：到时间之前，组好的邮件原文存在本地「定时发送」里，后台到点用 SMTP 发出。
//! MailBeacon 关着的时候发不了，下次打开时补发已经到时间的邮件。

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::{drafts::safe_account, imap::Summary};

/// 界面里的虚拟文件夹
pub const OUTBOX: &str = "__outbox";
/// 被服务器拒绝这么多次后不再自动重试，等用户处理（断网、超时不算次数）
pub const MAX_ATTEMPTS: u32 = 5;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    pub account_id: String,
    pub id: u32,
    pub compose_session_id: Option<String>,
    pub compose_revision: Option<u64>,
    /// 计划发送的时间（毫秒）
    pub send_at: i64,
    pub created: i64,
    pub subject: String,
    /// 显示用的收件人
    pub to: String,
    /// 信封上的收件人（含抄送、密送）
    pub recipients: Vec<String>,
    pub message_id: String,
    /// 被服务器拒绝的次数（到 MAX_ATTEMPTS 就停）
    pub attempts: u32,
    /// 一共试过几次（决定重试间隔）
    pub tries: u32,
    pub last_error: Option<String>,
    /// 失败后下次重试的时间
    pub next_try: i64,
    /// 正在交给 SMTP：发送前先记下，中途被关掉时重启后不自动重发
    pub sending: bool,
}

impl Item {
    pub fn due(&self, now: i64) -> bool {
        !self.sending && self.send_at <= now && self.next_try <= now && self.attempts < MAX_ATTEMPTS
    }

    /// 记下一次失败；下次重试的间隔逐渐拉长（1、5、15、60 分钟，之后每小时）。
    /// `rejected` 表示服务器明确拒收：这种才计入放弃的次数，断网、超时一直按小时重试。
    #[allow(dead_code)]
    pub fn failed(&mut self, error: &str, now: i64, rejected: bool) {
        self.sending = false;
        self.tries += 1;
        if rejected {
            self.attempts += 1;
        }
        self.last_error = Some(error.to_string());
        let minutes = [1, 5, 15, 60][(self.tries as usize - 1).min(3)];
        self.next_try = now + minutes * 60 * 1000;
    }

    /// 瞬态网络故障或休眠刚唤醒网卡未就绪时：首档 5 秒快速重试，随后进入 1/5/15/60 分钟指数退避。
    pub fn failed_transient_with_wake_grace(&mut self, error: &str, now: i64) {
        if self.tries == 0 {
            self.sending = false;
            self.tries = 1;
            self.last_error = Some(error.to_string());
            self.next_try = now + 5_000;
        } else {
            let prior_tries = self.tries;
            self.sending = false;
            self.tries = prior_tries + 1;
            self.last_error = Some(error.to_string());
            let minutes = [1, 5, 15, 60][((prior_tries as usize) - 1).min(3)];
            self.next_try = now + minutes * 60 * 1000;
        }
    }

    /// 在列表里显示成一封邮件；日期是计划发送的时间。
    pub fn summary(&self, from_name: &str, from_addr: &str, receive_epoch: u64) -> Summary {
        Summary {
            account_id: self.account_id.clone(),
            receive_epoch,
            folder: OUTBOX.into(),
            uid: self.id,
            from_name: from_name.into(),
            from_addr: from_addr.into(),
            to: self.to.clone(),
            subject: self.subject.clone(),
            date: self.send_at,
            seen: true,
            message_id: self.message_id.trim_matches(['<', '>']).to_string(),
            ..Default::default()
        }
    }
}

pub struct Outbox {
    dir: PathBuf,
    /// 读写文件时串行，避免后台发送和界面操作同时改同一封
    lock: Mutex<()>,
    revs: Mutex<HashMap<String, u64>>,
}

/// 原子写入：先写临时文件再改名，断电时不会留下半个文件。
fn write(path: &std::path::Path, data: &[u8]) -> Result<()> {
    crate::durable_fs::atomic_write(path, data)
}

impl Outbox {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lock: Default::default(),
            revs: Mutex::default(),
        }
    }

    pub fn account_revision(&self, account_id: &str) -> u64 {
        self.revs
            .lock()
            .unwrap()
            .get(account_id)
            .copied()
            .unwrap_or(0)
    }

    fn bump_revision(&self, account_id: &str) {
        let mut revs = self.revs.lock().unwrap();
        *revs.entry(account_id.to_owned()).or_default() += 1;
    }

    fn account_dir(&self, account_id: &str) -> Result<PathBuf> {
        Ok(self.dir.join(safe_account(account_id)?))
    }

    fn file(&self, account_id: &str, id: u32, ext: &str) -> Result<PathBuf> {
        Ok(self.account_dir(account_id)?.join(format!("{id}.{ext}")))
    }

    /// 存一封定时邮件：发出用的原文，以及取消定时后转成草稿用的原文（保留密送）。
    pub fn add(&self, mut item: Item, send_raw: &[u8], draft_raw: &[u8]) -> Result<Item> {
        let _guard = self.lock.lock().unwrap();
        match (&item.compose_session_id, item.compose_revision) {
            (Some(session), Some(revision)) if !session.is_empty() => {
                if let Some(existing) =
                    self.existing_session_unlocked(session, revision, &item.account_id)?
                {
                    return Ok(existing);
                }
            }
            (None, None) => {}
            _ => bail!("定时发送缺少完整写信会话身份"),
        }
        let dir = self.account_dir(&item.account_id)?;
        crate::private_fs::create_private_dir(&dir)?;
        // 编号只增不减，取消或发出后也不复用；计数文件坏了也不能和现有的重号
        let counter = dir.join("next_id");
        let recorded: u32 = std::fs::read_to_string(&counter)
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(1);
        let mut existing = 0;
        for entry in std::fs::read_dir(&dir)? {
            let name = entry?.file_name();
            if let Some(id) = name
                .to_string_lossy()
                .split('.')
                .next()
                .and_then(|v| v.parse::<u32>().ok())
            {
                existing = existing.max(id);
            }
        }
        let exhausted = || anyhow!("定时邮件编号已耗尽");
        let next = recorded.max(existing.checked_add(1).ok_or_else(exhausted)?);
        let following = next.checked_add(1).ok_or_else(exhausted)?;
        item.id = next;
        if item.created == 0 {
            item.created = chrono::Utc::now().timestamp_millis();
        }
        write(&counter, following.to_string().as_bytes())?;
        write(&dir.join(format!("{next}.eml")), send_raw)?;
        write(&dir.join(format!("{next}.draft")), draft_raw)?;
        write(
            &dir.join(format!("{next}.json")),
            &serde_json::to_vec(&item)?,
        )?;
        drop(_guard);
        self.bump_revision(&item.account_id);
        Ok(item)
    }

    pub fn get(&self, account_id: &str, id: u32) -> Result<Item> {
        let data = std::fs::read(self.file(account_id, id, "json")?)
            .map_err(|_| anyhow!("这封定时邮件已经发出或取消"))?;
        Ok(serde_json::from_slice(&data)?)
    }

    pub fn raw(&self, account_id: &str, id: u32) -> Result<Vec<u8>> {
        std::fs::read(self.file(account_id, id, "eml")?)
            .map_err(|_| anyhow!("这封定时邮件已经发出或取消"))
    }

    pub fn draft_raw(&self, account_id: &str, id: u32) -> Result<Vec<u8>> {
        std::fs::read(self.file(account_id, id, "draft")?)
            .map_err(|_| anyhow!("这封定时邮件已经发出或取消"))
    }

    /// 在锁里读出最新的内容再修改、写回，不会覆盖别处刚做的改动（例如发送中改了时间）。
    pub fn modify(&self, account_id: &str, id: u32, f: impl FnOnce(&mut Item)) -> Result<Item> {
        let _guard = self.lock.lock().unwrap();
        let path = self.file(account_id, id, "json")?;
        let data = std::fs::read(&path).map_err(|_| anyhow!("这封定时邮件已经发出或取消"))?;
        let mut item: Item = serde_json::from_slice(&data)?;
        f(&mut item);
        write(&path, &serde_json::to_vec(&item)?)?;
        Ok(item)
    }

    /// 启动时：上次发送到一半被关掉的邮件可能已经发出了，不自动重发，等用户看过「已发送」再决定。
    pub fn recover_interrupted(&self) -> Result<usize> {
        let mut n = 0;
        for item in self.list(None)?.into_iter().filter(|i| i.sending) {
            self.modify(&item.account_id, item.id, |i| {
                i.sending = false;
                i.attempts = MAX_ATTEMPTS;
                i.last_error = Some(
                    "上次发送时 MailBeacon 被关闭，邮件可能已经发出。请先看看「已发送」，确实没发出再点「立即发送」".into(),
                );
            })?;
            n += 1;
        }
        Ok(n)
    }

    pub fn remove(&self, account_id: &str, id: u32) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        // Preserve ownership before removing the active entry: stale editor recovery must not resend it.
        if self.file(account_id, id, "json")?.exists() {
            let item = self.get(account_id, id)?;
            if item.compose_session_id.is_some() {
                write(
                    &self.file(account_id, id, "owner")?,
                    &serde_json::to_vec(&item)?,
                )?;
            }
        }
        // 先删描述文件：中途失败时剩下的原文不会再被当成待发邮件
        let mut removed_any = false;
        for ext in ["json", "eml", "draft"] {
            match std::fs::remove_file(self.file(account_id, id, ext)?) {
                Ok(()) => removed_any = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        drop(_guard);
        if removed_any {
            self.bump_revision(account_id);
        }
        Ok(())
    }

    /// 某个账号（或全部账号）的定时邮件，按计划时间从早到晚。
    pub fn list(&self, account_id: Option<&str>) -> Result<Vec<Item>> {
        let accounts: Vec<String> = match account_id {
            Some(a) => vec![safe_account(a)?.to_string()],
            None => match std::fs::read_dir(&self.dir) {
                Ok(entries) => entries
                    .flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(e.into()),
            },
        };
        let mut out = Vec::new();
        for account in accounts {
            let Ok(entries) = std::fs::read_dir(self.account_dir(&account)?) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                match std::fs::read(&path)
                    .ok()
                    .and_then(|d| serde_json::from_slice::<Item>(&d).ok())
                {
                    Some(item) if item.account_id == account => out.push(item),
                    _ => eprintln!("跳过损坏的定时邮件：{}", path.display()),
                }
            }
        }
        out.sort_by_key(|i| (i.send_at, i.id));
        Ok(out)
    }

    /// 已经到时间、该发出的邮件。
    pub fn due(&self, now: i64) -> Result<Vec<Item>> {
        Ok(self
            .list(None)?
            .into_iter()
            .filter(|i| i.due(now))
            .collect())
    }

    /// 计算距离最近一封可执行定时邮件（含退避重试时刻）的等待时长；空队列或全部已停止自动重试时返回 `None`。
    pub fn next_wake_duration(&self, now_ms: i64) -> Option<std::time::Duration> {
        let items = self.list(None).ok()?;
        let earliest = items
            .into_iter()
            .filter(|i| !i.sending && i.attempts < MAX_ATTEMPTS)
            .map(|i| i.send_at.max(i.next_try))
            .min()?;
        if earliest <= now_ms {
            Some(std::time::Duration::ZERO)
        } else {
            Some(std::time::Duration::from_millis((earliest - now_ms) as u64))
        }
    }

    /// 网络恢复、睡眠唤醒或离线重连唤醒时，清除纯瞬态网络故障（`!sending && attempts == 0`）的退避时间戳，
    /// 使已到计划时间的定时邮件能够立即补发，同时严格保持 `attempts > 0`（服务端拒收/待确认）记录不被误触发。
    pub fn reset_transient_backoff(&self, account_id: Option<&str>, now_ms: i64) -> Result<usize> {
        let candidates: Vec<(String, u32)> = self
            .list(account_id)?
            .into_iter()
            .filter(|i| !i.sending && i.attempts == 0 && i.next_try > now_ms)
            .map(|i| (i.account_id, i.id))
            .collect();
        let mut reset = 0usize;
        for (acct, id) in candidates {
            if let Ok(updated) = self.modify(&acct, id, |i| {
                if !i.sending && i.attempts == 0 && i.next_try > now_ms {
                    i.next_try = now_ms;
                }
            }) && updated.next_try <= now_ms
            {
                reset += 1;
            }
        }
        Ok(reset)
    }

    pub fn remove_account(&self, account_id: &str) {
        let _guard = self.lock.lock().unwrap();
        if let Ok(dir) = self.account_dir(account_id) {
            let _ = std::fs::remove_dir_all(dir);
        }
        drop(_guard);
        self.bump_revision(account_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outbox() -> (Outbox, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Outbox::new(dir.path().to_path_buf()), dir)
    }

    fn item(account: &str, send_at: i64) -> Item {
        Item {
            account_id: account.into(),
            send_at,
            subject: "周报".into(),
            to: "老板".into(),
            recipients: vec!["boss@x.com".into()],
            message_id: "<m1@x.com>".into(),
            ..Default::default()
        }
    }

    #[test]
    fn scheduled_mail_is_kept_with_both_send_and_draft_copies() {
        let (o, dir) = outbox();
        let a = o.add(item("a", 1000), b"send", b"draft").unwrap();
        let b = o.add(item("a", 500), b"send2", b"draft2").unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        assert_eq!(o.raw("a", 1).unwrap(), b"send");
        assert_eq!(o.draft_raw("a", 1).unwrap(), b"draft");
        let ids: Vec<_> = o.list(Some("a")).unwrap().iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![2, 1], "按计划时间排");
        assert!(o.list(Some("b")).unwrap().is_empty());
        // 重新打开（重启）后还在
        let again = Outbox::new(dir.path().to_path_buf());
        assert_eq!(again.get("a", 1).unwrap().send_at, 1000);
        again.remove("a", 1).unwrap();
        assert!(again.get("a", 1).is_err());
        let c = again.add(item("a", 1), b"s", b"d").unwrap();
        assert_eq!(c.id, 3, "编号不复用，界面上不会把新邮件当成旧的");
    }

    #[test]
    fn due_mail_respects_retry_backoff_and_gives_up_eventually() {
        let (o, _dir) = outbox();
        o.add(item("a", 1000), b"s", b"d").unwrap();
        o.add(item("b", 5000), b"s", b"d").unwrap();
        assert!(o.due(999).unwrap().is_empty());
        let due = o.due(1000).unwrap();
        assert_eq!(due.len(), 1);
        let it = o
            .modify("a", due[0].id, |i| i.failed("连接超时", 1000, true))
            .unwrap();
        let due_a = |now| {
            o.due(now)
                .unwrap()
                .into_iter()
                .filter(|i| i.account_id == "a")
                .count()
        };
        assert_eq!(due_a(1000 + 59_000), 0, "一分钟后再试");
        assert_eq!(due_a(1000 + 60_000), 1);
        for _ in 1..MAX_ATTEMPTS {
            o.modify("a", it.id, |i| i.failed("连接超时", 0, true))
                .unwrap();
        }
        assert!(
            o.due(i64::MAX / 2)
                .unwrap()
                .iter()
                .all(|i| i.account_id == "b"),
            "失败太多次就不再自动重试"
        );
        assert_eq!(
            o.get("a", 1).unwrap().last_error.as_deref(),
            Some("连接超时")
        );
    }

    #[test]
    fn a_failure_never_overwrites_a_newer_send_time() {
        let (o, _dir) = outbox();
        let it = o.add(item("a", 1000), b"s", b"d").unwrap();
        // 发送进行中用户改了时间，随后这次发送失败
        o.modify("a", it.id, |i| i.send_at = 9_999_999).unwrap();
        o.modify("a", it.id, |i| i.failed("连接超时", 1000, false))
            .unwrap();
        let now = o.get("a", it.id).unwrap();
        assert_eq!(now.send_at, 9_999_999);
        assert_eq!(now.last_error.as_deref(), Some("连接超时"));
    }

    #[test]
    fn connection_problems_keep_retrying_hourly_but_rejections_give_up() {
        let mut it = item("a", 0);
        for _ in 0..20 {
            it.failed("网络不可用", 0, false);
        }
        assert!(it.attempts < MAX_ATTEMPTS, "离线不算失败次数");
        assert_eq!(it.next_try, 60 * 60 * 1000, "最长一小时重试一次");
        let mut it = item("a", 0);
        for _ in 0..MAX_ATTEMPTS {
            it.failed("收件人被拒绝", 0, true);
        }
        assert!(!it.due(i64::MAX / 2));
    }

    #[test]
    fn mail_being_sent_is_not_sent_twice_and_an_interrupted_send_waits_for_the_user() {
        let (o, dir) = outbox();
        let it = o.add(item("a", 1000), b"s", b"d").unwrap();
        o.modify("a", it.id, |i| i.sending = true).unwrap();
        assert!(o.due(5000).unwrap().is_empty(), "正在发送的不再取出");
        // 发送途中程序被关掉：重启后不自动重发，让用户决定
        let again = Outbox::new(dir.path().to_path_buf());
        assert_eq!(again.recover_interrupted().unwrap(), 1);
        let held = again.get("a", it.id).unwrap();
        assert!(!held.sending && !held.due(i64::MAX / 2));
        assert!(held.last_error.unwrap().contains("可能已经发出"));
    }

    #[test]
    fn a_damaged_id_counter_never_reuses_a_pending_id() {
        let (o, dir) = outbox();
        o.add(item("a", 1), b"one", b"d").unwrap();
        o.add(item("a", 2), b"two", b"d").unwrap();
        std::fs::write(dir.path().join("a").join("next_id"), "").unwrap();
        let c = o.add(item("a", 3), b"three", b"d").unwrap();
        assert_eq!(c.id, 3);
        assert_eq!(o.raw("a", 1).unwrap(), b"one");
        std::fs::write(dir.path().join("a/next_id"), u32::MAX.to_string()).unwrap();
        assert!(o.add(item("a", 4), b"four", b"d").is_err());
        assert_eq!(o.raw("a", 3).unwrap(), b"three");
        assert_eq!(o.add(item("b", 4), b"other", b"d").unwrap().id, 1);
    }

    #[test]
    fn shown_as_a_mail_in_the_scheduled_folder() {
        let s = item("a", 1234).summary("我", "me@x.com", 2);
        assert_eq!(s.receive_epoch, 2);
        assert_eq!(s.folder, OUTBOX);
        assert_eq!(s.date, 1234);
        assert_eq!(s.to, "老板");
        assert_eq!(s.message_id, "m1@x.com");
    }

    #[test]
    fn bad_account_ids_and_broken_files_are_handled() {
        let (o, dir) = outbox();
        assert!(o.add(item("../x", 1), b"s", b"d").is_err());
        o.add(item("a", 1), b"s", b"d").unwrap();
        std::fs::write(dir.path().join("a").join("9.json"), "{broken").unwrap();
        assert_eq!(o.list(Some("a")).unwrap().len(), 1, "坏文件跳过");
        o.remove_account("a");
        assert!(o.list(None).unwrap().is_empty());
    }

    #[test]
    fn reset_transient_backoff_wakes_network_retried_items_without_touching_rejected_or_future_ones()
     {
        let (o, _dir) = outbox();
        let transient_it = o.add(item("a", 1000), b"s1", b"d1").unwrap();
        let rejected_it = o.add(item("a", 1000), b"s2", b"d2").unwrap();
        let future_it = o.add(item("a", 90_000), b"s3", b"d3").unwrap();

        o.modify("a", transient_it.id, |i| {
            i.failed_transient_with_wake_grace("代理未响应", 1000);
            i.failed_transient_with_wake_grace("代理未响应", 6000);
        })
        .unwrap();
        o.modify("a", rejected_it.id, |i| {
            i.failed("550 User unknown", 1000, true)
        })
        .unwrap();
        o.modify("a", future_it.id, |i| {
            i.failed_transient_with_wake_grace("断网", 1000);
        })
        .unwrap();

        assert!(o.due(7000).unwrap().is_empty(), "退避期内默认未到期");
        let reset = o.reset_transient_backoff(Some("a"), 7000).unwrap();
        assert_eq!(reset, 1);

        let due_ids: Vec<u32> = o.due(7000).unwrap().into_iter().map(|i| i.id).collect();
        assert_eq!(
            due_ids,
            vec![transient_it.id],
            "仅已到计划时间的瞬态失败项立即恢复到期，服务端拒收项与未到点项保持原状"
        );
    }
}

impl Outbox {
    fn session_records(&self, session: &str) -> Result<Vec<(bool, Item)>> {
        let dirs = match std::fs::read_dir(&self.dir) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut records = vec![];
        for dir in dirs {
            let Ok(dir) = dir else {
                continue;
            };
            let Ok(ft) = dir.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(dir.path()) else {
                continue;
            };
            for file in files {
                let Ok(file) = file else {
                    continue;
                };
                let path = file.path();
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !matches!(ext, "json" | "owner") {
                    continue;
                }
                let bytes = match std::fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        eprintln!("跳过无法读取的发件箱记录 {:?}：{err}", path);
                        continue;
                    }
                };
                let item: Item = match serde_json::from_slice(&bytes) {
                    Ok(item) => item,
                    Err(err) => {
                        eprintln!("跳过损坏的发件箱记录 {:?}：{err}", path);
                        continue;
                    }
                };
                if item.compose_session_id.as_deref() == Some(session) {
                    records.push((ext == "owner", item));
                }
            }
        }
        Ok(records)
    }
    fn existing_session_unlocked(
        &self,
        session: &str,
        revision: u64,
        account: &str,
    ) -> Result<Option<Item>> {
        let records = self.session_records(session)?;
        if records.iter().any(|(ended, _)| *ended) {
            bail!("该写信会话的定时邮件已处理，请检查发送记录或已恢复的草稿");
        }
        if let Some((_, item)) = records.into_iter().next() {
            if item.account_id != account || item.compose_revision != Some(revision) {
                bail!("该写信会话已经定时发送，请先检查定时发送列表");
            }
            return Ok(Some(item));
        }
        Ok(None)
    }
    pub fn owns_compose_session(&self, session: &str) -> Result<bool> {
        let _guard = self.lock.lock().unwrap();
        Ok(!self.session_records(session)?.is_empty())
    }
    pub fn existing_compose_session(
        &self,
        session: &str,
        revision: u64,
        account: &str,
    ) -> Result<Option<Item>> {
        let _guard = self.lock.lock().unwrap();
        self.existing_session_unlocked(session, revision, account)
    }
}
#[cfg(test)]
mod productivity_tests {
    use super::*;
    #[test]
    fn productivity_scheduled_session_stays_owned_after_remove_and_restart() {
        let d = tempfile::tempdir().unwrap();
        let o = Outbox::new(d.path().into());
        let input = Item {
            account_id: "a".into(),
            compose_session_id: Some("session".into()),
            compose_revision: Some(3),
            ..Default::default()
        };
        let i = o.add(input.clone(), b"send", b"draft").unwrap();
        assert!(o.owns_compose_session("session").unwrap());
        assert_eq!(
            o.add(input, b"regenerated send", b"regenerated draft")
                .unwrap()
                .id,
            i.id
        );
        assert_eq!(o.list(None).unwrap().len(), 1);
        o.remove("a", i.id).unwrap();
        drop(o);
        let o = Outbox::new(d.path().into());
        assert!(o.owns_compose_session("session").unwrap());
        assert!(o.existing_compose_session("session", 3, "a").is_err());

        // Corrupt unrelated .json / .owner files must not break session queries or sending
        std::fs::write(d.path().join("a").join("corrupt.json"), b"{not-json").unwrap();
        std::fs::write(d.path().join("a").join("corrupt.owner"), b"\xff\xfe").unwrap();
        assert!(o.owns_compose_session("session").unwrap());
        assert!(!o.owns_compose_session("fresh-session").unwrap());
        let fresh = Item {
            account_id: "a".into(),
            compose_session_id: Some("fresh-session".into()),
            compose_revision: Some(1),
            ..Default::default()
        };
        assert!(o.add(fresh, b"send2", b"draft2").is_ok());
    }

    #[test]
    fn wake_grace_retries_fast_after_sleep_and_next_wake_duration_avoids_idle_polling() {
        let d = tempfile::tempdir().unwrap();
        let o = Outbox::new(d.path().into());
        assert_eq!(o.next_wake_duration(1_000), None, "空队列不触发轮询");

        let added = o
            .add(
                Item {
                    account_id: "a".into(),
                    send_at: 10_000,
                    recipients: vec!["r@x.com".into()],
                    ..Default::default()
                },
                b"send",
                b"draft",
            )
            .unwrap();
        assert_eq!(
            o.next_wake_duration(4_000),
            Some(std::time::Duration::from_millis(6_000))
        );
        assert_eq!(
            o.next_wake_duration(10_000),
            Some(std::time::Duration::ZERO)
        );

        // 首次瞬态失败（如休眠唤醒 Wi-Fi 尚未就绪）：5 秒快速重试，且不计入永久拒绝次数
        let t1 = o
            .modify("a", added.id, |i| {
                i.failed_transient_with_wake_grace("DNS temporary failure", 10_000)
            })
            .unwrap();
        assert_eq!(t1.attempts, 0);
        assert_eq!(t1.tries, 1);
        assert_eq!(t1.next_try, 15_000);
        assert_eq!(
            o.next_wake_duration(12_000),
            Some(std::time::Duration::from_millis(3_000))
        );

        // 连续瞬态失败进入 1m -> 5m -> 15m -> 60m 退避，且始终可自动恢复
        let expected_mins = [1, 5, 15, 60, 60];
        let mut clock = 15_000i64;
        for mins in expected_mins {
            let next = o
                .modify("a", added.id, |i| {
                    i.failed_transient_with_wake_grace("offline", clock)
                })
                .unwrap();
            assert_eq!(next.attempts, 0);
            assert_eq!(next.next_try, clock + mins * 60_000);
            clock = next.next_try;
        }

        // 达到 MAX_ATTEMPTS 后停止自动唤醒
        o.modify("a", added.id, |i| i.attempts = MAX_ATTEMPTS)
            .unwrap();
        assert_eq!(o.next_wake_duration(clock + 1), None);
    }
}
