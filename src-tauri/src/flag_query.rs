//! Order server snapshots against confirmed flag mutations without a time window.
use super::*;
use crate::mail_ref::{MessageRef, namespace};

#[derive(Default)]
pub(super) struct PendingFlags {
    pub seen: Option<(u64, bool)>,
    pub flagged: Option<(u64, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropagatedFlagUpdate {
    pub folder: String,
    pub uid_validity: u32,
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub gm_msgid: Option<String>,
    pub gm_labels: Option<Vec<String>>,
    pub flags_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingFlagRow {
    pub account_id: String,
    pub receive_epoch: u64,
    pub folder: String,
    pub uid_validity: u32,
    pub uid: u32,
    pub gm_msgid: Option<String>,
    pub seen: Option<bool>,
    pub flagged: Option<bool>,
    pub intent_seq: u64,
    pub attempts: u32,
}

struct PendingFlagLookup {
    by_ref: HashMap<(String, u32, u32), (Option<bool>, Option<bool>)>,
    by_gm: HashMap<String, (Option<bool>, Option<bool>)>,
}

impl PendingFlagLookup {
    fn load(conn: &Connection, account: &str) -> Result<Self> {
        let mut stmt = conn.prepare_cached(
            "SELECT folder, uid_validity, uid, gm_msgid, seen, flagged
             FROM mail_pending_flags
             WHERE account_id=?1
             ORDER BY intent_seq DESC",
        )?;
        let mut by_ref = HashMap::new();
        let mut by_gm = HashMap::new();
        let rows = stmt.query_map([account], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })?;
        for row in rows {
            let (folder, uv, uid, gm, seen, flagged) = row?;
            let flags = (seen.map(|v| v != 0), flagged.map(|v| v != 0));
            by_ref.insert((folder, uv, uid), flags);
            if !gm.is_empty() {
                by_gm.entry(gm).or_insert(flags);
            }
        }
        Ok(Self { by_ref, by_gm })
    }

    fn effective(
        &self,
        folder: &str,
        validity: u32,
        uid: u32,
        gm_msgid: &str,
    ) -> (Option<bool>, Option<bool>) {
        if self.by_ref.is_empty() && self.by_gm.is_empty() {
            return (None, None);
        }
        let (mut seen, mut flagged) = self
            .by_ref
            .get(&(folder.to_string(), validity, uid))
            .copied()
            .unwrap_or((None, None));
        if (seen.is_none() || flagged.is_none())
            && !gm_msgid.is_empty()
            && let Some(&(gs, gf)) = self.by_gm.get(gm_msgid)
        {
            if seen.is_none() {
                seen = gs;
            }
            if flagged.is_none() {
                flagged = gf;
            }
        }
        (seen, flagged)
    }
}

fn gm_labels_need_starred_sync(col_gm_labels: &str, flagged: bool) -> bool {
    if col_gm_labels.is_empty() {
        return flagged;
    }
    let Ok(labels) = serde_json::from_str::<Vec<String>>(col_gm_labels) else {
        return true;
    };
    let mut synced = labels.clone();
    sync_starred_label(&mut synced, flagged);
    synced != labels
}

fn invalidate_gmail_label_sidebar_status(
    tx: &Connection,
    storage: &str,
    labels: &HashSet<String>,
) -> rusqlite::Result<()> {
    if labels.is_empty() {
        return Ok(());
    }
    let catalog: Vec<(String, String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT folder, name, role FROM mail_folder_snapshot WHERE account_id=?1",
        )?;
        let rows = stmt.query_map([storage], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (path, name, role) in catalog {
        let f = imap::Folder { path, name, role };
        if imap::gmail_label_for_folder(&f).is_some_and(|lbl| labels.contains(&lbl)) {
            tx.prepare_cached("DELETE FROM mail_sidebar_status WHERE account_id=?1 AND folder=?2")?
                .execute(params![storage, f.path])?;
        }
    }
    Ok(())
}

fn clear_pending_in_tx(
    tx: &Connection,
    account: &str,
    folder: &str,
    validity: Option<u32>,
    uid: u32,
    gm_msgid: &str,
    clear_seen: bool,
    clear_flagged: bool,
) -> Result<()> {
    if !clear_seen && !clear_flagged {
        return Ok(());
    }
    tx.prepare_cached(
        "UPDATE mail_pending_flags SET
             seen = CASE WHEN ?5 THEN NULL ELSE seen END,
             flagged = CASE WHEN ?6 THEN NULL ELSE flagged END
         WHERE account_id=?1 AND folder=?2 AND uid=?3
           AND (?4 IS NULL OR uid_validity=?4)",
    )?
    .execute(params![
        account,
        folder,
        uid,
        validity,
        clear_seen,
        clear_flagged
    ])?;
    if !gm_msgid.is_empty() {
        tx.prepare_cached(
            "UPDATE mail_pending_flags SET
                 seen = CASE WHEN ?3 THEN NULL ELSE seen END,
                 flagged = CASE WHEN ?4 THEN NULL ELSE flagged END
             WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''",
        )?
        .execute(params![account, gm_msgid, clear_seen, clear_flagged])?;
    }
    tx.prepare_cached(
        "DELETE FROM mail_pending_flags WHERE account_id=?1 AND seen IS NULL AND flagged IS NULL",
    )?
    .execute([account])?;
    Ok(())
}

struct StagedRowUpdate {
    folder: String,
    uid_validity: u32,
    uid: u32,
    seen: bool,
    flagged: bool,
    gm_msgid: Option<String>,
    gm_labels: Option<Vec<String>>,
}

impl SearchIndex {
    /// Capture before a server read; a confirmed mutation advances this generation.
    pub(crate) fn flags_revision(&self, account: &str, folder: &str) -> u64 {
        self.flags_revisions
            .lock()
            .unwrap()
            .get(&(account.into(), folder.into()))
            .copied()
            .unwrap_or(0)
    }

    /// Advance a folder's `flags_revision` monotonically (e.g. when a move/archive/trash
    /// changes `INBOX` unread count so `Event::Unread` and `ItemResult` share one fence).
    pub(crate) fn bump_flags_revision(&self, account: &str, folder: &str) -> u64 {
        let mut revisions = self.flags_revisions.lock().unwrap();
        let entry = revisions
            .entry((account.to_owned(), folder.to_owned()))
            .or_default();
        *entry += 1;
        *entry
    }

    /// Apply a successful user mutation to its exact identity and return its generation.
    pub(crate) fn confirm_source_flags(
        &self,
        source: &MessageRef,
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<u64> {
        Ok(self.confirm_source_flags_detailed(source, seen, flagged)?.0)
    }

    /// Apply a successful user mutation, clearing superseded pending auto-flags and
    /// propagating across Gmail `gm_msgid` siblings in one SQLite transaction.
    #[allow(dead_code)]
    pub fn confirm_source_flags_detailed(
        &self,
        source: &MessageRef,
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(u64, Vec<PropagatedFlagUpdate>)> {
        source.validate()?;
        self.set_flags_at_validity_detailed(
            &namespace(&source.account_id, source.receive_epoch),
            &source.folder,
            &[source.uid],
            seen,
            flagged,
            Some(source.uid_validity),
            true,
        )
    }

    /// Apply a confirmed batch flag mutation to exact identities in one transaction.
    #[allow(dead_code)]
    pub(crate) fn confirm_source_flags_batch(
        &self,
        account_id: &str,
        receive_epoch: u64,
        folder: &str,
        uid_validity: u32,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<u64> {
        Ok(self
            .confirm_source_flags_batch_detailed(
                account_id,
                receive_epoch,
                folder,
                uid_validity,
                uids,
                seen,
                flagged,
            )?
            .0)
    }

    #[allow(dead_code)]
    pub fn confirm_source_flags_batch_detailed(
        &self,
        account_id: &str,
        receive_epoch: u64,
        folder: &str,
        uid_validity: u32,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(u64, Vec<PropagatedFlagUpdate>)> {
        if account_id.is_empty() || folder.is_empty() || receive_epoch == 0 || uid_validity == 0 {
            anyhow::bail!("邮件身份尚未确认，请联网刷新后重试");
        }
        self.set_flags_at_validity_detailed(
            &namespace(account_id, receive_epoch),
            folder,
            uids,
            seen,
            flagged,
            Some(uid_validity),
            true,
        )
    }

    pub(super) fn set_flags_at_validity_detailed(
        &self,
        account_id: &str,
        folder: &str,
        uids: &[u32],
        seen: Option<bool>,
        flagged: Option<bool>,
        validity: Option<u32>,
        clear_pending: bool,
    ) -> Result<(u64, Vec<PropagatedFlagUpdate>)> {
        let mut revisions = self.flags_revisions.lock().unwrap();
        if uids.is_empty() {
            let cur = revisions
                .entry((account_id.into(), folder.into()))
                .or_default();
            return Ok((*cur, Vec::new()));
        }
        let mut missing = Vec::new();
        let mut staged: Vec<StagedRowUpdate> = Vec::new();
        let mut sibling_folders: HashSet<String> = HashSet::new();
        let mut sidebar_changed = false;
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        {
            for &uid in uids {
                let stored: Option<(String, u32, String)> = tx
                    .prepare_cached(
                        "SELECT summary, uid_validity, gm_msgid FROM mail_index
                         WHERE account_id = ?1 AND folder = ?2 AND uid = ?3
                           AND (?4 IS NULL OR uid_validity = ?4)",
                    )?
                    .query_row(params![account_id, folder, uid, validity], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                    })
                    .optional()?;
                let Some((json, row_validity, col_gm_msgid)) = stored else {
                    missing.push(uid);
                    if clear_pending {
                        clear_pending_in_tx(
                            &tx,
                            account_id,
                            folder,
                            validity,
                            uid,
                            "",
                            seen.is_some(),
                            flagged.is_some(),
                        )?;
                    }
                    continue;
                };
                let Ok(mut summary) = serde_json::from_str::<Summary>(&json) else {
                    continue;
                };
                let gm_msgid = summary
                    .gm_msgid
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(col_gm_msgid);
                if !gm_msgid.is_empty() && summary.gm_msgid.is_none() {
                    summary.gm_msgid = Some(gm_msgid.clone());
                }
                if clear_pending {
                    clear_pending_in_tx(
                        &tx,
                        account_id,
                        folder,
                        Some(row_validity),
                        uid,
                        &gm_msgid,
                        seen.is_some(),
                        flagged.is_some(),
                    )?;
                }
                let next_seen = seen.unwrap_or(summary.seen);
                let next_flagged = flagged.unwrap_or(summary.flagged);
                let mut labels_changed = false;
                if !gm_msgid.is_empty() && flagged.is_some() {
                    let before_labels = summary.gm_labels.clone();
                    sync_starred_label(&mut summary.gm_labels, next_flagged);
                    labels_changed = summary.gm_labels != before_labels;
                }
                let flagged_changed = next_flagged != summary.flagged;
                if next_seen != summary.seen || flagged_changed || labels_changed {
                    summary.seen = next_seen;
                    summary.flagged = next_flagged;
                    let labels_col = serialize_gm_labels(&summary.gm_labels);
                    tx.prepare_cached(
                        "UPDATE mail_index SET
                             summary = ?4,
                             seen = ?5,
                             flagged = ?6,
                             gm_msgid = CASE WHEN ?7 != '' THEN ?7 ELSE gm_msgid END,
                             gm_labels = ?8
                         WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
                    )?
                    .execute(params![
                        account_id,
                        folder,
                        uid,
                        serde_json::to_string(&summary)?,
                        i64::from(next_seen),
                        i64::from(next_flagged),
                        gm_msgid,
                        labels_col,
                    ])?;
                    if flagged_changed || labels_changed {
                        sidebar_changed = true;
                    }
                }
                staged.push(StagedRowUpdate {
                    folder: folder.to_string(),
                    uid_validity: row_validity,
                    uid,
                    seen: next_seen,
                    flagged: next_flagged,
                    gm_msgid: (!gm_msgid.is_empty()).then(|| gm_msgid.clone()),
                    gm_labels: (!gm_msgid.is_empty()).then(|| summary.gm_labels.clone()),
                });

                if !gm_msgid.is_empty() {
                    let siblings: Vec<(String, u32, u32, String)> = {
                        let mut sib_stmt = tx.prepare_cached(
                            "SELECT folder, uid_validity, uid, summary FROM mail_index
                             WHERE account_id = ?1 AND gm_msgid = ?2 AND gm_msgid != ''
                               AND NOT (folder = ?3 AND uid = ?4)",
                        )?;
                        let rows = sib_stmt
                            .query_map(params![account_id, gm_msgid, folder, uid], |r| {
                                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                            })?;
                        rows.collect::<rusqlite::Result<Vec<_>>>()?
                    };
                    for (sib_folder, sib_uv, sib_uid, sib_json) in siblings {
                        let Ok(mut sib_summary) = serde_json::from_str::<Summary>(&sib_json) else {
                            continue;
                        };
                        let sib_seen = seen.unwrap_or(sib_summary.seen);
                        let sib_flagged = flagged.unwrap_or(sib_summary.flagged);
                        let before_labels = sib_summary.gm_labels.clone();
                        if flagged.is_some() {
                            sync_starred_label(&mut sib_summary.gm_labels, sib_flagged);
                        }
                        let sib_flagged_or_labels_changed = sib_flagged != sib_summary.flagged
                            || sib_summary.gm_labels != before_labels;
                        if sib_seen != sib_summary.seen || sib_flagged_or_labels_changed {
                            sib_summary.seen = sib_seen;
                            sib_summary.flagged = sib_flagged;
                            let sib_labels_col = serialize_gm_labels(&sib_summary.gm_labels);
                            tx.prepare_cached(
                                "UPDATE mail_index SET
                                     summary = ?4,
                                     seen = ?5,
                                     flagged = ?6,
                                     gm_labels = ?7
                                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
                            )?
                            .execute(params![
                                account_id,
                                sib_folder,
                                sib_uid,
                                serde_json::to_string(&sib_summary)?,
                                i64::from(sib_seen),
                                i64::from(sib_flagged),
                                sib_labels_col,
                            ])?;
                            if sib_flagged_or_labels_changed {
                                sidebar_changed = true;
                            }
                            sibling_folders.insert(sib_folder.clone());
                            staged.push(StagedRowUpdate {
                                folder: sib_folder,
                                uid_validity: sib_uv,
                                uid: sib_uid,
                                seen: sib_seen,
                                flagged: sib_flagged,
                                gm_msgid: Some(gm_msgid.clone()),
                                gm_labels: Some(sib_summary.gm_labels),
                            });
                        }
                    }
                }
            }
        }
        tx.commit()?;
        drop(conn);

        // Advance even for an idempotent confirmation: a previously started FETCH
        // may still contain an older server flag. Do not invalidate list coverage.
        let primary_rev = {
            let entry = revisions
                .entry((account_id.into(), folder.into()))
                .or_default();
            *entry += 1;
            *entry
        };
        for sib_folder in sibling_folders {
            if sib_folder != folder {
                *revisions
                    .entry((account_id.into(), sib_folder))
                    .or_default() += 1;
            }
        }
        let updates = staged
            .into_iter()
            .map(|u| {
                let rev = revisions
                    .get(&(account_id.into(), u.folder.clone()))
                    .copied()
                    .unwrap_or(primary_rev);
                PropagatedFlagUpdate {
                    folder: u.folder,
                    uid_validity: u.uid_validity,
                    uid: u.uid,
                    seen: u.seen,
                    flagged: u.flagged,
                    gm_msgid: u.gm_msgid,
                    gm_labels: u.gm_labels,
                    flags_revision: rev,
                }
            })
            .collect();

        if let Some(validity) = validity {
            let mut pending = self.unindexed_flags.lock().unwrap();
            for uid in missing {
                let flags = pending
                    .entry((account_id.into(), folder.into(), validity, uid))
                    .or_default();
                if let Some(seen) = seen {
                    flags.seen = Some((primary_rev, seen));
                }
                if let Some(flagged) = flagged {
                    flags.flagged = Some((primary_rev, flagged));
                }
            }
        }
        drop(revisions);
        if sidebar_changed {
            self.bump_sidebar_account_rev(account_id);
        }
        Ok((primary_rev, updates))
    }

    /// 阅读邮件时立即在本地 SQLite 将目标及全部 `gm_msgid` 兄弟副本标为已读，
    /// 并写入 `mail_pending_flags` 队列供后台合并刷新到 IMAP。
    #[allow(dead_code)]
    pub fn mark_auto_read_local(
        &self,
        source: &MessageRef,
    ) -> Result<(u64, Vec<PropagatedFlagUpdate>)> {
        source.validate()?;
        let storage = namespace(&source.account_id, source.receive_epoch);
        let mut revisions = self.flags_revisions.lock().unwrap();
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let stored: Option<(String, bool, String)> = tx
            .query_row(
                "SELECT summary, seen != 0, gm_msgid FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, source.folder, source.uid_validity, source.uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let pending_seen: Option<Option<i64>> = tx
            .query_row(
                "SELECT seen FROM mail_pending_flags
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, source.folder, source.uid_validity, source.uid],
                |r| r.get(0),
            )
            .optional()?;

        let gm_msgid = stored
            .as_ref()
            .map(|(json, _, col_gm)| {
                serde_json::from_str::<Summary>(json)
                    .ok()
                    .and_then(|s| s.gm_msgid)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| col_gm.clone())
            })
            .unwrap_or_default();

        let any_unread_sibling = if !gm_msgid.is_empty() {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_index WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != '' AND seen=0)",
                params![storage, gm_msgid],
                |r| r.get::<_, bool>(0),
            )?
        } else {
            false
        };

        if stored.as_ref().is_some_and(|(_, is_seen, _)| *is_seen)
            && pending_seen != Some(Some(0))
            && !any_unread_sibling
        {
            let cur = revisions
                .get(&(storage, source.folder.clone()))
                .copied()
                .unwrap_or(0);
            return Ok((cur, Vec::new()));
        }

        let primary_rev = {
            let entry = revisions
                .entry((storage.clone(), source.folder.clone()))
                .or_default();
            *entry += 1;
            *entry
        };

        let mut staged = Vec::new();
        let mut sibling_folders = HashSet::new();
        let mut unindexed = false;

        if let Some((json, _, _)) = stored {
            let mut summary: Summary = serde_json::from_str(&json)?;
            summary.seen = true;
            if !gm_msgid.is_empty() && summary.gm_msgid.is_none() {
                summary.gm_msgid = Some(gm_msgid.clone());
            }
            tx.execute(
                "UPDATE mail_index SET summary=?5, seen=1
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![
                    storage,
                    source.folder,
                    source.uid_validity,
                    source.uid,
                    serde_json::to_string(&summary)?,
                ],
            )?;
            staged.push(StagedRowUpdate {
                folder: source.folder.clone(),
                uid_validity: source.uid_validity,
                uid: source.uid,
                seen: true,
                flagged: summary.flagged,
                gm_msgid: (!gm_msgid.is_empty()).then(|| gm_msgid.clone()),
                gm_labels: (!gm_msgid.is_empty()).then(|| summary.gm_labels),
            });
        } else {
            unindexed = true;
        }

        if !gm_msgid.is_empty() {
            let siblings: Vec<(String, u32, u32, String)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT folder, uid_validity, uid, summary FROM mail_index
                     WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''
                       AND NOT (folder=?3 AND uid=?4)",
                )?;
                let rows = stmt
                    .query_map(params![storage, gm_msgid, source.folder, source.uid], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (sib_folder, sib_uv, sib_uid, sib_json) in siblings {
                let Ok(mut sib_summary) = serde_json::from_str::<Summary>(&sib_json) else {
                    continue;
                };
                if !sib_summary.seen {
                    sib_summary.seen = true;
                    tx.prepare_cached(
                        "UPDATE mail_index SET summary=?4, seen=1
                         WHERE account_id=?1 AND folder=?2 AND uid=?3",
                    )?
                    .execute(params![
                        storage,
                        sib_folder,
                        sib_uid,
                        serde_json::to_string(&sib_summary)?,
                    ])?;
                    sibling_folders.insert(sib_folder.clone());
                    staged.push(StagedRowUpdate {
                        folder: sib_folder,
                        uid_validity: sib_uv,
                        uid: sib_uid,
                        seen: true,
                        flagged: sib_summary.flagged,
                        gm_msgid: Some(gm_msgid.clone()),
                        gm_labels: Some(sib_summary.gm_labels),
                    });
                }
            }
            // Clear any conflicting sibling seen=0 pending entries and bind this canonical write
            tx.execute(
                "UPDATE mail_pending_flags SET seen = NULL
                 WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''
                   AND NOT (folder=?3 AND uid_validity=?4 AND uid=?5)",
                params![
                    storage,
                    gm_msgid,
                    source.folder,
                    source.uid_validity,
                    source.uid
                ],
            )?;
            tx.execute(
                "DELETE FROM mail_pending_flags WHERE account_id=?1 AND seen IS NULL AND flagged IS NULL",
                [&storage],
            )?;
        }

        let now = chrono::Utc::now().timestamp_millis();
        tx.execute(
            "INSERT INTO mail_pending_flags
                 (account_id, folder, uid_validity, uid, gm_msgid, seen, flagged, intent_seq, updated_at, attempts, next_retry_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, NULL, ?6, ?7, 0, 0)
             ON CONFLICT(account_id, folder, uid_validity, uid) DO UPDATE SET
                 gm_msgid = CASE WHEN excluded.gm_msgid != '' THEN excluded.gm_msgid ELSE mail_pending_flags.gm_msgid END,
                 seen = 1,
                 intent_seq = excluded.intent_seq,
                 updated_at = excluded.updated_at,
                 attempts = 0,
                 next_retry_at = 0",
            params![
                storage,
                source.folder,
                source.uid_validity,
                source.uid,
                gm_msgid,
                primary_rev,
                now,
            ],
        )?;
        tx.commit()?;
        drop(conn);

        for sib_folder in sibling_folders {
            if sib_folder != source.folder {
                *revisions.entry((storage.clone(), sib_folder)).or_default() += 1;
            }
        }
        let updates = staged
            .into_iter()
            .map(|u| {
                let rev = revisions
                    .get(&(storage.clone(), u.folder.clone()))
                    .copied()
                    .unwrap_or(primary_rev);
                PropagatedFlagUpdate {
                    folder: u.folder,
                    uid_validity: u.uid_validity,
                    uid: u.uid,
                    seen: u.seen,
                    flagged: u.flagged,
                    gm_msgid: u.gm_msgid,
                    gm_labels: u.gm_labels,
                    flags_revision: rev,
                }
            })
            .collect();

        if unindexed {
            let mut pending = self.unindexed_flags.lock().unwrap();
            let entry = pending
                .entry((
                    storage,
                    source.folder.clone(),
                    source.uid_validity,
                    source.uid,
                ))
                .or_default();
            entry.seen = Some((primary_rev, true));
        }
        Ok((primary_rev, updates))
    }

    #[allow(dead_code)]
    pub fn due_pending_flags(
        &self,
        account_id: &str,
        epoch: u64,
        now_ms: i64,
    ) -> Result<Vec<PendingFlagRow>> {
        let storage = namespace(account_id, epoch);
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT folder, uid_validity, uid, gm_msgid, seen, flagged, intent_seq, attempts
             FROM mail_pending_flags
             WHERE account_id=?1 AND next_retry_at <= ?2
             ORDER BY updated_at ASC, uid ASC",
        )?;
        let rows = stmt.query_map(params![storage, now_ms], |r| {
            let gm: String = r.get(3)?;
            let seen: Option<i64> = r.get(4)?;
            let flagged: Option<i64> = r.get(5)?;
            Ok(PendingFlagRow {
                account_id: account_id.to_string(),
                receive_epoch: epoch,
                folder: r.get(0)?,
                uid_validity: r.get(1)?,
                uid: r.get(2)?,
                gm_msgid: (!gm.is_empty()).then_some(gm),
                seen: seen.map(|v| v != 0),
                flagged: flagged.map(|v| v != 0),
                intent_seq: r.get(6)?,
                attempts: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    #[allow(dead_code)]
    pub fn next_pending_flag_retry_at(&self, account_id: &str, epoch: u64) -> Result<Option<i64>> {
        let storage = namespace(account_id, epoch);
        Ok(self.lock().query_row(
            "SELECT MIN(next_retry_at) FROM mail_pending_flags WHERE account_id=?1",
            [storage],
            |r| r.get(0),
        )?)
    }

    /// 网络恢复、睡眠唤醒或 IMAP 重连成功后，立即跨过瞬态网络失败的 `next_retry_at` 退避时间戳。
    pub fn reset_pending_flag_backoff(
        &self,
        account_id: &str,
        epoch: u64,
        now_ms: i64,
    ) -> Result<usize> {
        let storage = namespace(account_id, epoch);
        Ok(self.lock().execute(
            "UPDATE mail_pending_flags SET next_retry_at = ?2 WHERE account_id = ?1 AND next_retry_at > ?2",
            params![storage, now_ms],
        )?)
    }

    /// 仅当 `intent_seq` 与入队时一致时清理已刷入 IMAP 的待写标记（防止覆盖途中用户显式改回未读）。
    #[allow(dead_code)]
    pub fn complete_pending_flags(
        &self,
        account_id: &str,
        epoch: u64,
        folder: &str,
        uid_validity: u32,
        completed: &[(u32, u64)],
        clear_seen: bool,
        clear_flagged: bool,
    ) -> Result<usize> {
        if completed.is_empty() || (!clear_seen && !clear_flagged) {
            return Ok(0);
        }
        let storage = namespace(account_id, epoch);
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut touched = 0usize;
        for &(uid, expected_intent_seq) in completed {
            touched += tx.execute(
                "UPDATE mail_pending_flags SET
                     seen = CASE WHEN ?6 THEN NULL ELSE seen END,
                     flagged = CASE WHEN ?7 THEN NULL ELSE flagged END
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4 AND intent_seq=?5",
                params![
                    storage,
                    folder,
                    uid_validity,
                    uid,
                    expected_intent_seq,
                    clear_seen,
                    clear_flagged,
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM mail_pending_flags WHERE account_id=?1 AND seen IS NULL AND flagged IS NULL",
            [&storage],
        )?;
        tx.commit()?;
        Ok(touched)
    }

    #[allow(dead_code)]
    pub fn drop_stale_validity_pending_flags(
        &self,
        account_id: &str,
        epoch: u64,
        folder: &str,
        current_validity: u32,
    ) -> Result<usize> {
        if current_validity == 0 {
            return Ok(0);
        }
        let storage = namespace(account_id, epoch);
        Ok(self.lock().execute(
            "DELETE FROM mail_pending_flags WHERE account_id=?1 AND folder=?2 AND uid_validity != ?3",
            params![storage, folder, current_validity],
        )?)
    }

    #[allow(dead_code)]
    pub fn defer_pending_flags(
        &self,
        account_id: &str,
        epoch: u64,
        folder: &str,
        uid_validity: u32,
        uids: &[u32],
        retry_after_ms: i64,
        max_attempts: u32,
    ) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let storage = namespace(account_id, epoch);
        let next_at = chrono::Utc::now()
            .timestamp_millis()
            .saturating_add(retry_after_ms.max(0));
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        for &uid in uids {
            tx.execute(
                "UPDATE mail_pending_flags SET
                     attempts = attempts + 1,
                     next_retry_at = ?5
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, folder, uid_validity, uid, next_at],
            )?;
            if max_attempts > 0 {
                tx.execute(
                    "DELETE FROM mail_pending_flags
                     WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4 AND attempts >= ?5",
                    params![storage, folder, uid_validity, uid, max_attempts],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn clear_pending_flags(
        &self,
        source: &MessageRef,
        clear_seen: bool,
        clear_flagged: bool,
    ) -> Result<()> {
        source.validate()?;
        let storage = namespace(&source.account_id, source.receive_epoch);
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let gm_msgid: String = tx
            .query_row(
                "SELECT gm_msgid FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, source.folder, source.uid_validity, source.uid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        clear_pending_in_tx(
            &tx,
            &storage,
            &source.folder,
            Some(source.uid_validity),
            source.uid,
            &gm_msgid,
            clear_seen,
            clear_flagged,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 查找同一 Gmail `gm_msgid` 在本地索引中的其它文件夹有效 `MessageRef`（用于跨目录复用 `.eml` 正文缓存）。
    #[allow(dead_code)]
    pub fn sibling_sources_by_gm_msgid(&self, source: &MessageRef) -> Result<Vec<MessageRef>> {
        source.validate()?;
        let storage = namespace(&source.account_id, source.receive_epoch);
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        let conn: &Connection = &tx;
        let gm_msgid: Option<String> = conn
            .query_row(
                "SELECT gm_msgid FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, source.folder, source.uid_validity, source.uid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .filter(|s| !s.is_empty());
        let Some(gm_msgid) = gm_msgid else {
            return Ok(Vec::new());
        };
        let mut stmt = conn.prepare_cached(
            "SELECT folder, uid_validity, uid FROM mail_index
             WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != '' AND uid_validity > 0 AND uid > 0
               AND NOT (folder=?3 AND uid_validity=?4 AND uid=?5)
             ORDER BY
               CASE
                 WHEN upper(folder) = 'INBOX' THEN 0
                 WHEN EXISTS (
                     SELECT 1 FROM mail_folder_snapshot fs
                     WHERE fs.account_id = mail_index.account_id
                       AND fs.folder = mail_index.folder
                       AND fs.role = 'all'
                 ) THEN 1
                 ELSE 2
               END ASC,
               uid DESC",
        )?;
        let rows = stmt.query_map(
            params![
                storage,
                gm_msgid,
                source.folder,
                source.uid_validity,
                source.uid
            ],
            |r| {
                Ok(MessageRef {
                    account_id: source.account_id.clone(),
                    receive_epoch: source.receive_epoch,
                    folder: r.get(0)?,
                    uid_validity: r.get(1)?,
                    uid: r.get(2)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 在 Gmail 移入回收站/垃圾箱时，清理该 `source` 关联的其它非目标文件夹兄弟副本，返回受影响的文件夹名列表。
    #[allow(dead_code)]
    pub fn remove_gm_siblings_except(
        &self,
        source: &MessageRef,
        keep_folder: Option<&str>,
    ) -> Result<Vec<String>> {
        source.validate()?;
        let storage = namespace(&source.account_id, source.receive_epoch);
        let gm_msgid: Option<String> = self
            .lock()
            .query_row(
                "SELECT gm_msgid FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, source.folder, source.uid_validity, source.uid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .filter(|s| !s.is_empty());
        let Some(gm_msgid) = gm_msgid else {
            return Ok(Vec::new());
        };
        self.remove_gm_copies_inner(
            &storage,
            &gm_msgid,
            keep_folder,
            Some((&source.folder, source.uid_validity, source.uid)),
        )
    }

    #[allow(dead_code)]
    pub fn remove_gm_copies_except(
        &self,
        account_id: &str,
        epoch: u64,
        gm_msgid: &str,
        keep_folder: Option<&str>,
    ) -> Result<Vec<String>> {
        if gm_msgid.is_empty() {
            return Ok(Vec::new());
        }
        let storage = namespace(account_id, epoch);
        self.remove_gm_copies_inner(&storage, gm_msgid, keep_folder, None)
    }

    fn remove_gm_copies_inner(
        &self,
        storage: &str,
        gm_msgid: &str,
        keep_folder: Option<&str>,
        skip_exact: Option<(&str, u32, u32)>,
    ) -> Result<Vec<String>> {
        let mut revisions = self.revisions.lock().unwrap();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let targets: Vec<(String, u32, u32, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT folder, uid_validity, uid, gm_labels FROM mail_index
                 WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''",
            )?;
            let rows = stmt.query_map(params![storage, gm_msgid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut removed_per_folder: HashMap<(String, u32), usize> = HashMap::new();
        let mut touched_labels: HashSet<String> = HashSet::new();
        for (folder, uv, uid, raw_labels) in targets {
            if keep_folder.is_some_and(|keep| imap::mailbox_eq(&folder, keep)) {
                continue;
            }
            if !raw_labels.is_empty()
                && let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw_labels)
            {
                touched_labels.extend(parsed);
            }
            if skip_exact.is_some_and(|(sf, suv, suid)| folder == sf && uv == suv && uid == suid) {
                continue;
            }
            let n = tx.execute(
                "DELETE FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, folder, uv, uid],
            )?;
            if n > 0 {
                *removed_per_folder.entry((folder, uv)).or_default() += n;
            }
        }
        invalidate_gmail_label_sidebar_status(&tx, storage, &touched_labels)?;
        let now = chrono::Utc::now().timestamp_millis();
        let any_removed = !removed_per_folder.is_empty();
        let any_labels = !touched_labels.is_empty();
        let mut affected = Vec::new();
        for ((folder, uv), removed) in removed_per_folder {
            tx.execute(
                "UPDATE mail_index_meta SET
                    complete=CASE WHEN complete=1 OR (total>0 AND indexed=total AND total=?4) THEN 1 ELSE 0 END,
                    total=MAX(0,total-?4),
                    indexed=(SELECT COUNT(*) FROM mail_index WHERE account_id=?1 AND folder=?2),
                    body_indexed=(SELECT COALESCE(SUM(has_body),0) FROM mail_index WHERE account_id=?1 AND folder=?2),
                    updated_at=?5
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                params![storage, folder, uv, removed, now],
            )?;
            *revisions
                .entry((storage.to_owned(), folder.clone()))
                .or_default() += 1;
            if !affected.contains(&folder) {
                affected.push(folder);
            }
        }
        tx.commit()?;
        drop(conn);
        drop(revisions);
        if any_removed || any_labels {
            self.bump_sidebar_account_rev(storage);
        }
        Ok(affected)
    }

    /// 在 Gmail `UID STORE +/-X-GM-LABELS` 成功后，原子更新本地 `gm_labels`（及兄弟副本，若移除 `\Inbox` 则同步移除 `INBOX` 副本）。
    #[allow(dead_code)]
    pub fn update_gm_labels_for_source(
        &self,
        source: &MessageRef,
        add: &[String],
        remove: &[String],
    ) -> Result<(u64, Vec<PropagatedFlagUpdate>)> {
        source.validate()?;
        let storage = namespace(&source.account_id, source.receive_epoch);
        let add_norm: Vec<String> = add.iter().map(|l| imap::normalize_gmail_label(l)).collect();
        let remove_norm: Vec<String> = remove
            .iter()
            .map(|l| imap::normalize_gmail_label(l))
            .collect();
        let removing_inbox = remove_norm.iter().any(|l| l == "\\Inbox");

        // Respect lock order: flags_revisions -> revisions -> conn
        let mut flags_revs = self.flags_revisions.lock().unwrap();
        let mut struct_revs = self.revisions.lock().unwrap();
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let stored: Option<(String, String)> = tx
            .query_row(
                "SELECT summary, gm_msgid FROM mail_index
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![storage, source.folder, source.uid_validity, source.uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((json, col_gm)) = stored else {
            let entry = flags_revs
                .entry((storage, source.folder.clone()))
                .or_default();
            *entry += 1;
            return Ok((*entry, Vec::new()));
        };
        let target_summary: Summary = serde_json::from_str(&json)?;
        let gm_msgid = target_summary
            .gm_msgid
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or(col_gm);

        let rows: Vec<(String, u32, u32, String)> = if !gm_msgid.is_empty() {
            let mut stmt = tx.prepare_cached(
                "SELECT folder, uid_validity, uid, summary FROM mail_index
                 WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''",
            )?;
            let mapped = stmt.query_map(params![storage, gm_msgid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vec![(source.folder.clone(), source.uid_validity, source.uid, json)]
        };

        let mut staged = Vec::new();
        let mut touched_folders = HashSet::new();
        let now = chrono::Utc::now().timestamp_millis();

        for (row_folder, row_uv, row_uid, row_json) in rows {
            if removing_inbox
                && row_folder.eq_ignore_ascii_case("INBOX")
                && !source.folder.eq_ignore_ascii_case("INBOX")
            {
                let removed = tx.execute(
                    "DELETE FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                    params![storage, row_folder, row_uv, row_uid],
                )?;
                if removed > 0 {
                    tx.execute(
                        "UPDATE mail_index_meta SET
                            complete=CASE WHEN complete=1 OR (total>0 AND indexed=total AND total=?4) THEN 1 ELSE 0 END,
                            total=MAX(0,total-?4),
                            indexed=(SELECT COUNT(*) FROM mail_index WHERE account_id=?1 AND folder=?2),
                            body_indexed=(SELECT COALESCE(SUM(has_body),0) FROM mail_index WHERE account_id=?1 AND folder=?2),
                            updated_at=?5
                         WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                        params![storage, row_folder, row_uv, removed, now],
                    )?;
                    *struct_revs
                        .entry((storage.clone(), row_folder.clone()))
                        .or_default() += 1;
                    touched_folders.insert(row_folder);
                }
                continue;
            }
            let Ok(mut s) = serde_json::from_str::<Summary>(&row_json) else {
                continue;
            };
            for r in &remove_norm {
                s.gm_labels.retain(|l| l != r);
                if r == "\\Starred" {
                    s.flagged = false;
                }
            }
            for a in &add_norm {
                if !s.gm_labels.contains(a) {
                    s.gm_labels.push(a.clone());
                }
                if a == "\\Starred" {
                    s.flagged = true;
                }
            }
            let labels_col = serialize_gm_labels(&s.gm_labels);
            tx.execute(
                "UPDATE mail_index SET summary=?5, flagged=?6, gm_labels=?7
                 WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                params![
                    storage,
                    row_folder,
                    row_uv,
                    row_uid,
                    serde_json::to_string(&s)?,
                    i64::from(s.flagged),
                    labels_col,
                ],
            )?;
            touched_folders.insert(row_folder.clone());
            staged.push(StagedRowUpdate {
                folder: row_folder,
                uid_validity: row_uv,
                uid: row_uid,
                seen: s.seen,
                flagged: s.flagged,
                gm_msgid: (!gm_msgid.is_empty()).then(|| gm_msgid.clone()),
                gm_labels: Some(s.gm_labels),
            });
        }

        let touched_label_set: HashSet<String> =
            add_norm.iter().chain(remove_norm.iter()).cloned().collect();
        let sidebar_changed = !touched_folders.is_empty() || !touched_label_set.is_empty();
        invalidate_gmail_label_sidebar_status(&tx, &storage, &touched_label_set)?;

        tx.commit()?;
        drop(conn);
        drop(struct_revs);

        let primary_rev = {
            let entry = flags_revs
                .entry((storage.clone(), source.folder.clone()))
                .or_default();
            *entry += 1;
            *entry
        };
        for f in touched_folders {
            if f != source.folder {
                *flags_revs.entry((storage.clone(), f)).or_default() += 1;
            }
        }
        let updates = staged
            .into_iter()
            .map(|u| {
                let rev = flags_revs
                    .get(&(storage.clone(), u.folder.clone()))
                    .copied()
                    .unwrap_or(primary_rev);
                PropagatedFlagUpdate {
                    folder: u.folder,
                    uid_validity: u.uid_validity,
                    uid: u.uid,
                    seen: u.seen,
                    flagged: u.flagged,
                    gm_msgid: u.gm_msgid,
                    gm_labels: u.gm_labels,
                    flags_revision: rev,
                }
            })
            .collect();
        drop(flags_revs);
        if sidebar_changed {
            self.bump_sidebar_account_rev(&storage);
        }
        Ok((primary_rev, updates))
    }

    /// Reject a delayed FLAGS read atomically with its index update. False also means
    /// its corresponding UI event must not be published.
    pub(crate) fn update_flags_if_current(
        &self,
        account: &str,
        folder: &str,
        validity: u32,
        revision: u64,
        flags: &[(u32, bool, bool)],
    ) -> Result<bool> {
        let states: Vec<imap::FlagState> = flags
            .iter()
            .map(|&(uid, seen, flagged)| imap::FlagState {
                uid,
                seen,
                flagged,
                gm_msgid: None,
                gm_labels: None,
            })
            .collect();
        Ok(self
            .update_flag_states_if_current(account, folder, validity, revision, &states)?
            .0)
    }

    /// 原子校验 `flags_revision` 后更新已读/星标及可选的 Gmail `X-GM-LABELS`，
    /// 同时保护 `mail_pending_flags` 中尚未刷入 IMAP 的本地改动，并跨目录同步 `gm_msgid` 兄弟副本。
    pub fn update_flag_states_if_current(
        &self,
        account: &str,
        folder: &str,
        validity: u32,
        revision: u64,
        flags: &[imap::FlagState],
    ) -> Result<(bool, Vec<PropagatedFlagUpdate>)> {
        let mut revisions = self.flags_revisions.lock().unwrap();
        if validity == 0
            || revisions
                .get(&(account.into(), folder.into()))
                .copied()
                .unwrap_or(0)
                != revision
        {
            return Ok((false, Vec::new()));
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let current: Option<u32> = tx
            .query_row(
                "SELECT uid_validity FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                params![account, folder],
                |r| r.get(0),
            )
            .optional()?;
        if current.is_some_and(|current| current != validity) {
            return Ok((false, Vec::new()));
        }

        let mut staged: Vec<StagedRowUpdate> = Vec::new();
        let mut sibling_folders: HashSet<String> = HashSet::new();
        let mut sidebar_changed = false;
        let pending_lookup = PendingFlagLookup::load(&tx, account)?;

        // For large flag batches (e.g. non-CONDSTORE full INBOX refresh), load lightweight
        // indexed columns once instead of N per-UID queries; for small batches (CHANGEDSINCE),
        // use cached point lookups.
        let mut bulk_rows: Option<HashMap<u32, (bool, bool, String, String)>> = if flags.len() > 32
        {
            let any_incoming_gm = flags.iter().any(|f| {
                f.gm_msgid.as_deref().is_some_and(|s| !s.is_empty()) || f.gm_labels.is_some()
            });
            let has_gm_in_account: bool = any_incoming_gm
                || tx
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM mail_index WHERE account_id=?1 AND gm_msgid != '')",
                    )?
                    .query_row([account], |r| r.get(0))?;
            let mut map = HashMap::new();
            if !has_gm_in_account {
                let mut stmt = tx.prepare_cached(
                    "SELECT uid, seen, flagged FROM mail_index
                     WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                )?;
                let rows = stmt.query_map(params![account, folder, validity], |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, i64>(2)? != 0,
                    ))
                })?;
                for row in rows {
                    let (uid, seen, flagged) = row?;
                    map.insert(uid, (seen, flagged, String::new(), String::new()));
                }
            } else {
                let mut stmt = tx.prepare_cached(
                    "SELECT uid, seen, flagged, gm_msgid, gm_labels FROM mail_index
                     WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                )?;
                let rows = stmt.query_map(params![account, folder, validity], |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })?;
                for row in rows {
                    let (uid, seen, flagged, gm, lbls) = row?;
                    map.insert(uid, (seen, flagged, gm, lbls));
                }
            }
            Some(map)
        } else {
            None
        };

        for item in flags {
            let stored_meta: Option<(bool, bool, String, String)> = match bulk_rows.as_ref() {
                Some(map) => map.get(&item.uid).cloned(),
                None => tx
                    .prepare_cached(
                        "SELECT seen, flagged, gm_msgid, gm_labels FROM mail_index
                         WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                    )?
                    .query_row(params![account, folder, validity, item.uid], |r| {
                        Ok((
                            r.get::<_, i64>(0)? != 0,
                            r.get::<_, i64>(1)? != 0,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })
                    .optional()?,
            };
            let incoming_gm = item.gm_msgid.as_deref().unwrap_or("");
            let Some((col_seen, col_flagged, col_gm, col_labels)) = stored_meta else {
                let (p_seen, p_flagged) =
                    pending_lookup.effective(folder, validity, item.uid, incoming_gm);
                if let Some(pending) = self.unindexed_flags.lock().unwrap().get_mut(&(
                    account.into(),
                    folder.into(),
                    validity,
                    item.uid,
                )) {
                    pending.seen = Some((revision, p_seen.unwrap_or(item.seen)));
                    pending.flagged = Some((revision, p_flagged.unwrap_or(item.flagged)));
                }
                continue;
            };
            let col_gm_was_empty = col_gm.is_empty();
            let gm_msgid: String = if !incoming_gm.is_empty() {
                incoming_gm.to_string()
            } else {
                col_gm
            };
            let gm_msgid_backfilled = col_gm_was_empty && !gm_msgid.is_empty();

            let (pending_seen, pending_flagged) =
                pending_lookup.effective(folder, validity, item.uid, &gm_msgid);
            let next_seen = pending_seen.unwrap_or(item.seen);
            let next_flagged = pending_flagged.unwrap_or(item.flagged);

            let normalized_incoming_labels: Option<(Vec<String>, String)> =
                item.gm_labels.as_ref().map(|labels| {
                    let mut normalized: Vec<String> = labels
                        .iter()
                        .map(|l| imap::normalize_gmail_label(l))
                        .collect();
                    if !gm_msgid.is_empty() && pending_flagged.is_some() {
                        sync_starred_label(&mut normalized, next_flagged);
                    }
                    let col = serialize_gm_labels(&normalized);
                    (normalized, col)
                });

            let primary_needs_update = col_seen != next_seen
                || col_flagged != next_flagged
                || gm_msgid_backfilled
                || match &normalized_incoming_labels {
                    Some((_, next_labels_col)) => col_labels != *next_labels_col,
                    None => {
                        !gm_msgid.is_empty()
                            && gm_labels_need_starred_sync(&col_labels, next_flagged)
                    }
                };

            let mut final_primary_labels_col = col_labels;
            if primary_needs_update {
                let json: String = tx
                    .prepare_cached(
                        "SELECT summary FROM mail_index
                         WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                    )?
                    .query_row(params![account, folder, validity, item.uid], |r| r.get(0))?;
                let mut summary: Summary = serde_json::from_str(&json)?;
                if !gm_msgid.is_empty() && summary.gm_msgid.is_none() {
                    summary.gm_msgid = Some(gm_msgid.clone());
                }
                let next_labels = match &normalized_incoming_labels {
                    Some((labels, _)) => labels.clone(),
                    None => {
                        let mut cur = summary.gm_labels.clone();
                        if !gm_msgid.is_empty() {
                            sync_starred_label(&mut cur, next_flagged);
                        }
                        cur
                    }
                };
                let flagged_or_labels_changed = summary.flagged != next_flagged
                    || summary.gm_labels != next_labels
                    || gm_msgid_backfilled;
                if summary.seen != next_seen || flagged_or_labels_changed {
                    summary.seen = next_seen;
                    summary.flagged = next_flagged;
                    summary.gm_labels = next_labels.clone();
                    let labels_col = serialize_gm_labels(&summary.gm_labels);
                    tx.prepare_cached(
                        "UPDATE mail_index SET
                             summary=?5, seen=?6, flagged=?7,
                             gm_msgid=CASE WHEN ?8 != '' THEN ?8 ELSE gm_msgid END,
                             gm_labels=?9
                         WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                    )?
                    .execute(params![
                        account,
                        folder,
                        validity,
                        item.uid,
                        serde_json::to_string(&summary)?,
                        i64::from(next_seen),
                        i64::from(next_flagged),
                        gm_msgid,
                        labels_col,
                    ])?;
                    if flagged_or_labels_changed {
                        sidebar_changed = true;
                    }
                    final_primary_labels_col = labels_col;
                    staged.push(StagedRowUpdate {
                        folder: folder.to_string(),
                        uid_validity: validity,
                        uid: item.uid,
                        seen: next_seen,
                        flagged: next_flagged,
                        gm_msgid: (!gm_msgid.is_empty()).then(|| gm_msgid.clone()),
                        gm_labels: (!gm_msgid.is_empty()).then(|| next_labels.clone()),
                    });
                }
                if let Some(map) = bulk_rows.as_mut() {
                    map.insert(
                        item.uid,
                        (
                            next_seen,
                            next_flagged,
                            gm_msgid.clone(),
                            final_primary_labels_col,
                        ),
                    );
                }
            }

            if !gm_msgid.is_empty() {
                let expected_sib_labels: Option<(Vec<String>, String)> =
                    normalized_incoming_labels.as_ref().map(|(labels, _)| {
                        let mut sib_labels = labels.clone();
                        sync_starred_label(&mut sib_labels, next_flagged);
                        let col = serialize_gm_labels(&sib_labels);
                        (sib_labels, col)
                    });
                let siblings: Vec<(String, u32, u32, bool, bool, String)> = {
                    let mut sib_stmt = tx.prepare_cached(
                        "SELECT folder, uid_validity, uid, seen, flagged, gm_labels FROM mail_index
                         WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''
                           AND NOT (folder=?3 AND uid=?4)",
                    )?;
                    let rows =
                        sib_stmt.query_map(params![account, gm_msgid, folder, item.uid], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, u32>(1)?,
                                r.get::<_, u32>(2)?,
                                r.get::<_, i64>(3)? != 0,
                                r.get::<_, i64>(4)? != 0,
                                r.get::<_, String>(5)?,
                            ))
                        })?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                for (sib_folder, sib_uv, sib_uid, sib_seen, sib_flagged, sib_col_labels) in siblings
                {
                    let sib_needs_update = sib_seen != next_seen
                        || sib_flagged != next_flagged
                        || match &expected_sib_labels {
                            Some((_, expected_col)) => sib_col_labels != *expected_col,
                            None => gm_labels_need_starred_sync(&sib_col_labels, next_flagged),
                        };
                    if !sib_needs_update {
                        continue;
                    }
                    let sib_json: String = tx
                        .prepare_cached(
                            "SELECT summary FROM mail_index
                             WHERE account_id=?1 AND folder=?2 AND uid=?3",
                        )?
                        .query_row(params![account, sib_folder, sib_uid], |r| r.get(0))?;
                    let Ok(mut sib_summary) = serde_json::from_str::<Summary>(&sib_json) else {
                        continue;
                    };
                    let sib_labels = match &expected_sib_labels {
                        Some((labels, _)) => labels.clone(),
                        None => {
                            let mut cur = sib_summary.gm_labels.clone();
                            sync_starred_label(&mut cur, next_flagged);
                            cur
                        }
                    };
                    let sib_flagged_or_labels_changed =
                        sib_summary.flagged != next_flagged || sib_summary.gm_labels != sib_labels;
                    if sib_summary.seen != next_seen || sib_flagged_or_labels_changed {
                        sib_summary.seen = next_seen;
                        sib_summary.flagged = next_flagged;
                        sib_summary.gm_labels = sib_labels.clone();
                        let sib_labels_col = serialize_gm_labels(&sib_summary.gm_labels);
                        tx.prepare_cached(
                            "UPDATE mail_index SET summary=?4, seen=?5, flagged=?6, gm_labels=?7
                             WHERE account_id=?1 AND folder=?2 AND uid=?3",
                        )?
                        .execute(params![
                            account,
                            sib_folder,
                            sib_uid,
                            serde_json::to_string(&sib_summary)?,
                            i64::from(next_seen),
                            i64::from(next_flagged),
                            sib_labels_col,
                        ])?;
                        if sib_flagged_or_labels_changed {
                            sidebar_changed = true;
                        }
                        if sib_folder == folder
                            && sib_uv == validity
                            && let Some(map) = bulk_rows.as_mut()
                        {
                            map.insert(
                                sib_uid,
                                (next_seen, next_flagged, gm_msgid.clone(), sib_labels_col),
                            );
                        }
                        sibling_folders.insert(sib_folder.clone());
                        staged.push(StagedRowUpdate {
                            folder: sib_folder,
                            uid_validity: sib_uv,
                            uid: sib_uid,
                            seen: next_seen,
                            flagged: next_flagged,
                            gm_msgid: Some(gm_msgid.clone()),
                            gm_labels: Some(sib_labels),
                        });
                    }
                }
            }
        }
        tx.commit()?;
        drop(conn);

        for sib_folder in sibling_folders {
            if sib_folder != folder {
                *revisions.entry((account.into(), sib_folder)).or_default() += 1;
            }
        }
        let updates = staged
            .into_iter()
            .map(|u| {
                let rev = revisions
                    .get(&(account.into(), u.folder.clone()))
                    .copied()
                    .unwrap_or(revision);
                PropagatedFlagUpdate {
                    folder: u.folder,
                    uid_validity: u.uid_validity,
                    uid: u.uid,
                    seen: u.seen,
                    flagged: u.flagged,
                    gm_msgid: u.gm_msgid,
                    gm_labels: u.gm_labels,
                    flags_revision: rev,
                }
            })
            .collect();
        drop(revisions);
        if sidebar_changed {
            self.bump_sidebar_account_rev(account);
        }
        Ok((true, updates))
    }

    /// A stale generation must never be published. A cache write failure alone
    /// must not stop delivery of otherwise valid new mail.
    pub(crate) fn snapshot_summaries_for_publish(
        &self,
        account: &str,
        folder: &str,
        validity: u32,
        revision: Option<u64>,
        summaries: &mut [Summary],
    ) -> bool {
        match self.upsert_snapshot_summaries(account, folder, validity, revision, summaries) {
            Ok(current) => current,
            Err(error) => {
                eprintln!("更新本地摘要失败（{folder}）：{error:#}");
                // A competing generation change can also reject the write itself.
                !self
                    .folder_meta(account, folder)
                    .ok()
                    .flatten()
                    .is_some_and(|meta| meta.0 > validity)
            }
        }
    }

    /// A reconnect can contain new mail as well as old flags. Keep new messages,
    /// but merge confirmed flags from the same full identity when the read is old,
    /// and always honor durable `mail_pending_flags` entries not yet flushed to IMAP.
    pub(crate) fn upsert_snapshot_summaries(
        &self,
        account: &str,
        folder: &str,
        validity: u32,
        revision: Option<u64>,
        summaries: &mut [Summary],
    ) -> Result<bool> {
        let mut revisions = self.flags_revisions.lock().unwrap();
        let current_revision = revisions
            .get(&(account.into(), folder.into()))
            .copied()
            .unwrap_or(0);
        if self
            .folder_meta(account, folder)?
            .is_some_and(|meta| meta.0 > validity)
        {
            return Ok(false);
        }
        {
            let conn = self.lock();
            let pending_lookup = PendingFlagLookup::load(&conn, account)?;
            for summary in summaries.iter_mut() {
                if revision != Some(current_revision) {
                    let old: Option<(bool, bool)> = conn
                        .prepare_cached(
                            "SELECT seen, flagged FROM mail_index WHERE account_id=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",
                        )?
                        .query_row(params![account, folder, validity, summary.uid], |r| {
                            Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)? != 0))
                        })
                        .optional()?;
                    if let Some((old_seen, old_flagged)) = old {
                        summary.seen = old_seen;
                        summary.flagged = old_flagged;
                        if !summary.gm_labels.is_empty() || summary.gm_msgid.is_some() {
                            sync_starred_label(&mut summary.gm_labels, summary.flagged);
                        }
                    } else if let Some(pending) = self.unindexed_flags.lock().unwrap().get(&(
                        account.into(),
                        folder.into(),
                        validity,
                        summary.uid,
                    )) {
                        if let Some((_, seen)) = pending
                            .seen
                            .filter(|(confirmed, _)| revision.is_none_or(|read| *confirmed > read))
                        {
                            summary.seen = seen;
                        }
                        if let Some((_, flagged)) = pending
                            .flagged
                            .filter(|(confirmed, _)| revision.is_none_or(|read| *confirmed > read))
                        {
                            summary.flagged = flagged;
                            if summary.gm_msgid.is_some() {
                                sync_starred_label(&mut summary.gm_labels, summary.flagged);
                            }
                        }
                    }
                }
                let gm_msgid = summary.gm_msgid.as_deref().unwrap_or("");
                let (p_seen, p_flagged) =
                    pending_lookup.effective(folder, validity, summary.uid, gm_msgid);
                if let Some(seen) = p_seen {
                    summary.seen = seen;
                }
                if let Some(flagged) = p_flagged {
                    summary.flagged = flagged;
                    if !gm_msgid.is_empty() {
                        sync_starred_label(&mut summary.gm_labels, flagged);
                    }
                }
            }
        }
        self.record_snapshot(account, folder, validity)?;
        self.upsert_summaries(account, folder, validity, summaries)?;
        let mut sibling_folders = HashSet::new();
        let mut sibling_sidebar_changed = false;
        if revision == Some(current_revision)
            && summaries
                .iter()
                .any(|s| s.gm_msgid.as_deref().is_some_and(|g| !g.is_empty()))
        {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            for summary in summaries.iter() {
                let Some(gm_msgid) = summary.gm_msgid.as_deref().filter(|s| !s.is_empty()) else {
                    continue;
                };
                // Propagate newly observed flags/labels to existing siblings unless guarded by pending_flags
                let siblings: Vec<(String, u32, bool, bool)> = {
                    let mut stmt = tx.prepare_cached(
                        "SELECT folder, uid, seen, flagged FROM mail_index
                         WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''
                           AND NOT (folder=?3 AND uid=?4)",
                    )?;
                    let rows =
                        stmt.query_map(params![account, gm_msgid, folder, summary.uid], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, u32>(1)?,
                                r.get::<_, i64>(2)? != 0,
                                r.get::<_, i64>(3)? != 0,
                            ))
                        })?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                for (sib_folder, sib_uid, sib_seen, sib_flagged) in siblings {
                    if sib_seen == summary.seen && sib_flagged == summary.flagged {
                        continue;
                    }
                    let sib_json: String = tx
                        .prepare_cached(
                            "SELECT summary FROM mail_index
                             WHERE account_id=?1 AND folder=?2 AND uid=?3",
                        )?
                        .query_row(params![account, sib_folder, sib_uid], |r| r.get(0))?;
                    let Ok(mut sib) = serde_json::from_str::<Summary>(&sib_json) else {
                        continue;
                    };
                    if sib.seen != summary.seen || sib.flagged != summary.flagged {
                        let before_labels = sib.gm_labels.clone();
                        let sib_flagged_changed = sib.flagged != summary.flagged;
                        sib.seen = summary.seen;
                        sib.flagged = summary.flagged;
                        sync_starred_label(&mut sib.gm_labels, sib.flagged);
                        let sib_labels_col = serialize_gm_labels(&sib.gm_labels);
                        tx.prepare_cached(
                            "UPDATE mail_index SET summary=?4, seen=?5, flagged=?6, gm_labels=?7
                             WHERE account_id=?1 AND folder=?2 AND uid=?3",
                        )?
                        .execute(params![
                            account,
                            sib_folder,
                            sib_uid,
                            serde_json::to_string(&sib)?,
                            i64::from(sib.seen),
                            i64::from(sib.flagged),
                            sib_labels_col,
                        ])?;
                        if sib_flagged_changed || sib.gm_labels != before_labels {
                            sibling_sidebar_changed = true;
                        }
                        sibling_folders.insert(sib_folder);
                    }
                }
            }
            tx.commit()?;
        }
        for sib_folder in sibling_folders {
            if sib_folder != folder {
                *revisions.entry((account.into(), sib_folder)).or_default() += 1;
            }
        }
        {
            let mut pending = self.unindexed_flags.lock().unwrap();
            for summary in summaries {
                pending.remove(&(account.into(), folder.into(), validity, summary.uid));
            }
        }
        drop(revisions);
        if sibling_sidebar_changed {
            self.bump_sidebar_account_rev(account);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> MessageRef {
        MessageRef {
            account_id: "a".into(),
            receive_epoch: 2,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 1,
        }
    }
    fn seeded() -> (SearchIndex, String) {
        let index = SearchIndex::in_memory().unwrap();
        let source = source();
        let key = namespace(&source.account_id, source.receive_epoch);
        index
            .record_snapshot(&key, &source.folder, source.uid_validity)
            .unwrap();
        index
            .upsert_summaries(
                &key,
                &source.folder,
                source.uid_validity,
                &[Summary {
                    account_id: source.account_id,
                    receive_epoch: source.receive_epoch,
                    folder: source.folder.clone(),
                    uid_validity: source.uid_validity,
                    uid: source.uid,
                    ..Default::default()
                }],
            )
            .unwrap();
        (index, key)
    }

    #[test]
    fn delayed_watcher_flags_are_rejected_but_new_reads_can_accept_later_server_changes() {
        let (index, key) = seeded();
        let before = index.flags_revision(&key, "INBOX");
        let confirmed = index
            .confirm_source_flags(&source(), None, Some(true))
            .unwrap();
        assert!(confirmed > before);
        assert!(
            !index
                .update_flags_if_current(&key, "INBOX", 7, before, &[(1, false, false)])
                .unwrap()
        );
        assert!(index.snapshot_summary(&source()).unwrap().flagged);
        assert!(
            index
                .update_flags_if_current(&key, "INBOX", 7, confirmed, &[(1, true, false)])
                .unwrap()
        );
        let latest = index.snapshot_summary(&source()).unwrap();
        assert!(
            latest.seen && !latest.flagged,
            "a new server read must not be ignored forever"
        );
    }

    #[test]
    fn stale_reconnect_keeps_new_mail_and_preserves_flags_only_for_the_exact_identity() {
        let (index, key) = seeded();
        let before = index.flags_revision(&key, "INBOX");
        let old = index.snapshot_summary(&source()).unwrap();
        index
            .confirm_source_flags(&source(), None, Some(true))
            .unwrap();
        let mut batch = vec![
            old.clone(),
            Summary {
                uid: 2,
                subject: "new mail".into(),
                ..old
            },
        ];
        index
            .upsert_snapshot_summaries(&key, "INBOX", 7, Some(before), &mut batch)
            .unwrap();
        assert!(batch[0].flagged);
        assert!(!batch[1].flagged);
        assert_eq!(index.count(&key, "INBOX").unwrap(), 2);
        assert_eq!(batch[1].subject, "new mail");
        assert!(
            !index
                .update_flags_if_current(
                    &key,
                    "INBOX",
                    8,
                    index.flags_revision(&key, "INBOX"),
                    &[(1, false, false)]
                )
                .unwrap()
        );
        let other_epoch = namespace("a", 3);
        assert_eq!(index.flags_revision(&other_epoch, "INBOX"), 0);
        assert_eq!(index.flags_revision(&key, "Sent"), 0);
    }

    #[test]
    fn stale_first_summary_keeps_a_confirmation_made_before_the_message_was_indexed() {
        let index = SearchIndex::in_memory().unwrap();
        let source = source();
        let key = namespace(&source.account_id, source.receive_epoch);
        let before = index.flags_revision(&key, &source.folder);
        index
            .confirm_source_flags(&source, None, Some(true))
            .unwrap();
        let mut summaries = vec![Summary {
            account_id: source.account_id.clone(),
            receive_epoch: source.receive_epoch,
            folder: source.folder.clone(),
            uid_validity: source.uid_validity,
            uid: source.uid,
            ..Default::default()
        }];
        index
            .upsert_snapshot_summaries(
                &key,
                &source.folder,
                source.uid_validity,
                Some(before),
                &mut summaries,
            )
            .unwrap();
        assert!(
            summaries[0].flagged,
            "a confirmation must survive the first delayed summary for an online page"
        );
        assert!(index.snapshot_summary(&source).unwrap().flagged);
    }

    #[test]
    fn a_fresh_flags_read_supersedes_an_unindexed_confirmation_before_its_first_summary() {
        let index = SearchIndex::in_memory().unwrap();
        let source = source();
        let key = namespace(&source.account_id, source.receive_epoch);
        let before = index.flags_revision(&key, &source.folder);
        let revision = index
            .confirm_source_flags(&source, None, Some(true))
            .unwrap();
        assert!(
            index
                .update_flags_if_current(&key, &source.folder, 7, revision, &[(1, true, false)])
                .unwrap()
        );
        let mut summaries = vec![Summary {
            account_id: source.account_id.clone(),
            receive_epoch: source.receive_epoch,
            folder: source.folder.clone(),
            uid_validity: source.uid_validity,
            uid: source.uid,
            ..Default::default()
        }];
        index
            .upsert_snapshot_summaries(
                &key,
                &source.folder,
                source.uid_validity,
                Some(before),
                &mut summaries,
            )
            .unwrap();
        assert!(
            !summaries[0].flagged,
            "a newer accepted server read must replace an unindexed confirmation"
        );
        assert!(summaries[0].seen);
    }

    #[test]
    fn an_old_generation_snapshot_is_never_publishable_over_a_newer_index_generation() {
        let (index, key) = seeded();
        let mut old = vec![index.snapshot_summary(&source()).unwrap()];
        index.record_snapshot(&key, "INBOX", 8).unwrap();
        assert!(
            !index.snapshot_summaries_for_publish(&key, "INBOX", 7, Some(0), &mut old),
            "a rejected UIDVALIDITY 7 batch must never replace the UI generation 8"
        );
        assert_eq!(index.folder_meta(&key, "INBOX").unwrap().unwrap().0, 8);
    }

    #[test]
    fn confirmation_never_rewrites_a_reused_uid_from_another_validity() {
        let (index, _) = seeded();
        let changed = MessageRef {
            uid_validity: 8,
            ..source()
        };
        index
            .confirm_source_flags(&changed, None, Some(true))
            .unwrap();
        assert!(!index.snapshot_summary(&source()).unwrap().flagged);
    }

    #[test]
    fn gmail_gm_msgid_propagates_seen_and_starred_across_siblings_while_standard_imap_stays_isolated()
     {
        let index = SearchIndex::in_memory().unwrap();
        let key = namespace("g", 1);
        for (folder, uv) in [("INBOX", 7), ("[Gmail]/All Mail", 9), ("Sent", 11)] {
            index.record_snapshot(&key, folder, uv).unwrap();
        }
        let gm_id = "1817492038471928374";
        index
            .upsert_summaries(
                &key,
                "INBOX",
                7,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "INBOX".into(),
                    uid_validity: 7,
                    uid: 10,
                    message_id: "same@rfc.test".into(),
                    gm_msgid: Some(gm_id.into()),
                    gm_labels: vec!["\\Inbox".into()],
                    ..Default::default()
                }],
            )
            .unwrap();
        index
            .upsert_summaries(
                &key,
                "[Gmail]/All Mail",
                9,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "[Gmail]/All Mail".into(),
                    uid_validity: 9,
                    uid: 500,
                    message_id: "same@rfc.test".into(),
                    gm_msgid: Some(gm_id.into()),
                    gm_labels: vec!["\\Inbox".into()],
                    ..Default::default()
                }],
            )
            .unwrap();
        // Non-Gmail row sharing RFC message_id (gm_msgid = None) MUST stay isolated
        index
            .upsert_summaries(
                &key,
                "Sent",
                11,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "Sent".into(),
                    uid_validity: 11,
                    uid: 3,
                    message_id: "same@rfc.test".into(),
                    gm_msgid: None,
                    ..Default::default()
                }],
            )
            .unwrap();

        let inbox_ref = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 10,
        };
        let all_ref = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "[Gmail]/All Mail".into(),
            uid_validity: 9,
            uid: 500,
        };
        let sent_ref = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "Sent".into(),
            uid_validity: 11,
            uid: 3,
        };

        let all_rev_before = index.flags_revision(&key, "[Gmail]/All Mail");
        let (_, updates) = index
            .confirm_source_flags_detailed(&inbox_ref, Some(true), Some(true))
            .unwrap();
        assert_eq!(updates.len(), 2, "must update INBOX + All Mail sibling");
        assert!(index.flags_revision(&key, "[Gmail]/All Mail") > all_rev_before);

        let all_after = index.snapshot_summary(&all_ref).unwrap();
        assert!(all_after.seen && all_after.flagged);
        assert!(all_after.gm_labels.contains(&"\\Starred".to_string()));

        let sent_after = index.snapshot_summary(&sent_ref).unwrap();
        assert!(
            !sent_after.seen && !sent_after.flagged,
            "standard IMAP RFC Message-ID sibling without gm_msgid must remain isolated"
        );
    }

    #[test]
    fn auto_read_pending_flags_survive_stale_and_fresh_server_reads_and_respect_intent_seq_cas() {
        let index = SearchIndex::in_memory().unwrap();
        let key = namespace("g", 1);
        index.record_snapshot(&key, "INBOX", 7).unwrap();
        index.record_snapshot(&key, "[Gmail]/All Mail", 9).unwrap();
        let gm_id = "1817492038471999999";
        index
            .upsert_summaries(
                &key,
                "INBOX",
                7,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "INBOX".into(),
                    uid_validity: 7,
                    uid: 21,
                    gm_msgid: Some(gm_id.into()),
                    gm_labels: vec!["\\Inbox".into()],
                    ..Default::default()
                }],
            )
            .unwrap();
        index
            .upsert_summaries(
                &key,
                "[Gmail]/All Mail",
                9,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "[Gmail]/All Mail".into(),
                    uid_validity: 9,
                    uid: 921,
                    gm_msgid: Some(gm_id.into()),
                    gm_labels: vec!["\\Inbox".into()],
                    ..Default::default()
                }],
            )
            .unwrap();

        let inbox_ref = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 21,
        };
        let all_ref = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "[Gmail]/All Mail".into(),
            uid_validity: 9,
            uid: 921,
        };

        let (auto_rev, updates) = index.mark_auto_read_local(&inbox_ref).unwrap();
        assert!(auto_rev > 0);
        assert_eq!(updates.len(), 2);
        assert!(index.snapshot_summary(&inbox_ref).unwrap().seen);
        assert!(index.snapshot_summary(&all_ref).unwrap().seen);

        let due = index.due_pending_flags("g", 1, i64::MAX).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].seen, Some(true));
        let queued_seq = due[0].intent_seq;

        // Even a NEW server read captured AFTER mark_auto_read_local (before IMAP STORE flushes!)
        // returning seen=false must NOT revert local seen=true on either INBOX or All Mail!
        let fresh_inbox_rev = index.flags_revision(&key, "INBOX");
        assert!(
            index
                .update_flags_if_current(&key, "INBOX", 7, fresh_inbox_rev, &[(21, false, false)])
                .unwrap()
        );
        assert!(
            index.snapshot_summary(&inbox_ref).unwrap().seen,
            "unflushed pending auto-read must block server seen=false bounce-back"
        );
        let mut incoming_all = vec![Summary {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "[Gmail]/All Mail".into(),
            uid_validity: 9,
            uid: 921,
            seen: false,
            gm_msgid: Some(gm_id.into()),
            gm_labels: vec!["\\Inbox".into()],
            ..Default::default()
        }];
        let fresh_all_rev = index.flags_revision(&key, "[Gmail]/All Mail");
        index
            .upsert_snapshot_summaries(
                &key,
                "[Gmail]/All Mail",
                9,
                Some(fresh_all_rev),
                &mut incoming_all,
            )
            .unwrap();
        assert!(
            incoming_all[0].seen,
            "sibling snapshot publish must also honor pending auto-read by gm_msgid"
        );

        // Defer & retry scheduling check
        index
            .defer_pending_flags("g", 1, "INBOX", 7, &[21], 5_000, 10)
            .unwrap();
        assert!(index.next_pending_flag_retry_at("g", 1).unwrap().is_some());

        // Complete with wrong intent_seq does NOT clear pending entry; matching intent_seq clears it
        assert_eq!(
            index
                .complete_pending_flags("g", 1, "INBOX", 7, &[(21, queued_seq + 99)], true, false)
                .unwrap(),
            0
        );
        assert_eq!(
            index
                .complete_pending_flags("g", 1, "INBOX", 7, &[(21, queued_seq)], true, false)
                .unwrap(),
            1
        );
        assert!(
            index
                .due_pending_flags("g", 1, i64::MAX)
                .unwrap()
                .is_empty()
        );

        // Once flushed and cleared, a subsequent server unread change IS accepted normally
        let post_flush_rev = index.flags_revision(&key, "INBOX");
        assert!(
            index
                .update_flags_if_current(&key, "INBOX", 7, post_flush_rev, &[(21, false, false)])
                .unwrap()
        );
        assert!(!index.snapshot_summary(&inbox_ref).unwrap().seen);
    }

    #[test]
    fn gmail_sibling_sources_removal_and_label_updates_keep_index_consistent() {
        let index = SearchIndex::in_memory().unwrap();
        let key = namespace("g", 1);
        index
            .save_folders(
                "g",
                1,
                &[
                    imap::Folder {
                        path: "INBOX".into(),
                        name: "收件箱".into(),
                        role: "inbox".into(),
                    },
                    imap::Folder {
                        path: "[Gmail]/All Mail".into(),
                        name: "所有邮件".into(),
                        role: "all".into(),
                    },
                    imap::Folder {
                        path: "[Gmail]/Trash".into(),
                        name: "已删除".into(),
                        role: "trash".into(),
                    },
                ],
            )
            .unwrap();
        for (f, uv) in [("INBOX", 7), ("[Gmail]/All Mail", 9)] {
            index.record_snapshot(&key, f, uv).unwrap();
        }
        let gm_id = "1817492038471888888";
        index
            .upsert_summaries(
                &key,
                "INBOX",
                7,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "INBOX".into(),
                    uid_validity: 7,
                    uid: 5,
                    gm_msgid: Some(gm_id.into()),
                    gm_labels: vec!["\\Inbox".into(), "Work".into()],
                    ..Default::default()
                }],
            )
            .unwrap();
        index.save_meta(&key, "INBOX", 7, false, 1, 1, 0).unwrap();
        index
            .upsert_summaries(
                &key,
                "[Gmail]/All Mail",
                9,
                &[Summary {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "[Gmail]/All Mail".into(),
                    uid_validity: 9,
                    uid: 55,
                    gm_msgid: Some(gm_id.into()),
                    gm_labels: vec!["\\Inbox".into(), "Work".into()],
                    ..Default::default()
                }],
            )
            .unwrap();
        index
            .save_meta(&key, "[Gmail]/All Mail", 9, false, 1, 1, 0)
            .unwrap();

        let all_ref = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "[Gmail]/All Mail".into(),
            uid_validity: 9,
            uid: 55,
        };
        let siblings = index.sibling_sources_by_gm_msgid(&all_ref).unwrap();
        assert_eq!(siblings.len(), 1);
        assert_eq!((siblings[0].folder.as_str(), siblings[0].uid), ("INBOX", 5));

        // Archive from All Mail (-X-GM-LABELS \Inbox): removes INBOX copy and updates All Mail labels
        index
            .update_gm_labels_for_source(&all_ref, &["Project".into()], &["\\Inbox".into()])
            .unwrap();
        assert_eq!(index.count(&key, "INBOX").unwrap(), 0);
        let updated_all = index.snapshot_summary(&all_ref).unwrap();
        assert_eq!(updated_all.gm_labels, vec!["Work", "Project"]);

        // Trash cleanup removes all remaining non-Trash copies
        let removed = index
            .remove_gm_copies_except("g", 1, gm_id, Some("[Gmail]/Trash"))
            .unwrap();
        assert_eq!(removed, vec!["[Gmail]/All Mail"]);
        assert_eq!(index.count(&key, "[Gmail]/All Mail").unwrap(), 0);
    }

    #[test]
    fn sibling_and_pending_flag_queries_use_partial_gm_msgid_indexes() {
        let index = SearchIndex::in_memory().unwrap();
        let key = namespace("g", 1);
        let conn = index.lock();

        let sib_plan: Vec<String> = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT folder, uid_validity, uid, seen, flagged, gm_labels
                 FROM mail_index
                 WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''
                   AND NOT (folder=?3 AND uid=?4)",
            )
            .unwrap()
            .query_map(params![key, "12345", "INBOX", 1u32], |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            sib_plan
                .iter()
                .any(|line| line.contains("USING INDEX mail_index_gm_msgid")),
            "sibling lookup must use partial index mail_index_gm_msgid, got: {sib_plan:?}"
        );

        let pend_plan: Vec<String> = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 UPDATE mail_pending_flags SET seen = NULL
                 WHERE account_id=?1 AND gm_msgid=?2 AND gm_msgid != ''",
            )
            .unwrap()
            .query_map(params![key, "12345"], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            pend_plan
                .iter()
                .any(|line| line.contains("USING INDEX mail_pending_flags_gm_msgid")),
            "pending flags gm_msgid lookup must use mail_pending_flags_gm_msgid, got: {pend_plan:?}"
        );
    }

    #[test]
    fn update_flag_states_fast_path_skips_unchanged_writes_and_heals_out_of_sync_siblings() {
        let index = SearchIndex::in_memory().unwrap();
        let non_gm = namespace("std", 1);
        index.record_snapshot(&non_gm, "INBOX", 7).unwrap();
        let std_batch: Vec<Summary> = (1..=45u32)
            .map(|uid| Summary {
                account_id: "std".into(),
                receive_epoch: 1,
                folder: "INBOX".into(),
                uid_validity: 7,
                uid,
                seen: uid % 2 == 0,
                flagged: uid % 5 == 0,
                ..Default::default()
            })
            .collect();
        index
            .upsert_summaries(&non_gm, "INBOX", 7, &std_batch)
            .unwrap();

        let rev_before: u64 = index
            .lock()
            .query_row(
                "SELECT revision FROM mail_index_revision WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let std_flags: Vec<imap::FlagState> = std_batch
            .iter()
            .map(|m| imap::FlagState {
                uid: m.uid,
                seen: m.seen,
                flagged: m.flagged,
                gm_msgid: None,
                gm_labels: None,
            })
            .collect();
        let f_rev = index.flags_revision(&non_gm, "INBOX");
        let (applied, updates) = index
            .update_flag_states_if_current(&non_gm, "INBOX", 7, f_rev, &std_flags)
            .unwrap();
        assert!(applied);
        assert!(updates.is_empty());
        let rev_after: u64 = index
            .lock()
            .query_row(
                "SELECT revision FROM mail_index_revision WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            rev_after, rev_before,
            "unchanged bulk (>32) non-Gmail flag sync must perform 0 UPDATEs"
        );

        // Gmail bulk (>32) test: unchanged INBOX row must STILL heal an out-of-sync All Mail sibling
        // and honor mail_pending_flags!
        let gm_key = namespace("g", 1);
        index.record_snapshot(&gm_key, "INBOX", 7).unwrap();
        index
            .record_snapshot(&gm_key, "[Gmail]/All Mail", 9)
            .unwrap();
        let gm_inbox: Vec<Summary> = (1..=40u32)
            .map(|uid| Summary {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "INBOX".into(),
                uid_validity: 7,
                uid,
                seen: uid == 10,
                flagged: false,
                gm_msgid: Some(format!("gm-{uid}")),
                gm_labels: vec!["\\Inbox".into()],
                ..Default::default()
            })
            .collect();
        let gm_all: Vec<Summary> = (1..=40u32)
            .map(|uid| Summary {
                account_id: "g".into(),
                receive_epoch: 1,
                folder: "[Gmail]/All Mail".into(),
                uid_validity: 9,
                uid: 1000 + uid,
                // uid 10 intentionally out of sync (seen=false in All Mail, seen=true in INBOX)
                seen: false,
                flagged: false,
                gm_msgid: Some(format!("gm-{uid}")),
                gm_labels: vec!["\\Inbox".into()],
                ..Default::default()
            })
            .collect();
        index
            .upsert_summaries(&gm_key, "INBOX", 7, &gm_inbox)
            .unwrap();
        index
            .upsert_summaries(&gm_key, "[Gmail]/All Mail", 9, &gm_all)
            .unwrap();

        // Queue a pending auto-read on uid 15 so server seen=false must NOT revert it
        let ref_15 = MessageRef {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 15,
        };
        index.mark_auto_read_local(&ref_15).unwrap();

        let gm_flags: Vec<imap::FlagState> = (1..=40u32)
            .map(|uid| imap::FlagState {
                uid,
                seen: uid == 10, // uid 10 already seen=true in INBOX; uid 15 server says false
                flagged: false,
                gm_msgid: Some(format!("gm-{uid}")),
                gm_labels: Some(vec!["\\Inbox".into()]),
            })
            .collect();
        let inbox_rev = index.flags_revision(&gm_key, "INBOX");
        let all_rev_before = index.flags_revision(&gm_key, "[Gmail]/All Mail");
        let (ok, propagated) = index
            .update_flag_states_if_current(&gm_key, "INBOX", 7, inbox_rev, &gm_flags)
            .unwrap();
        assert!(ok);
        assert_eq!(
            propagated.len(),
            1,
            "only the out-of-sync All Mail sibling (uid 1010) should be updated"
        );
        assert_eq!(propagated[0].folder, "[Gmail]/All Mail");
        assert_eq!(propagated[0].uid, 1010);
        assert!(propagated[0].seen);
        assert!(index.flags_revision(&gm_key, "[Gmail]/All Mail") > all_rev_before);

        // Pending auto-read on uid 15 must remain seen=true on both INBOX and All Mail
        assert!(index.snapshot_summary(&ref_15).unwrap().seen);
        assert!(
            index
                .snapshot_summary(&MessageRef {
                    account_id: "g".into(),
                    receive_epoch: 1,
                    folder: "[Gmail]/All Mail".into(),
                    uid_validity: 9,
                    uid: 1015,
                })
                .unwrap()
                .seen
        );

        // Second identical pass must now produce 0 updates and 0 revision changes
        let rev_before_2: u64 = index
            .lock()
            .query_row(
                "SELECT revision FROM mail_index_revision WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (ok2, propagated2) = index
            .update_flag_states_if_current(&gm_key, "INBOX", 7, inbox_rev, &gm_flags)
            .unwrap();
        assert!(ok2);
        assert!(propagated2.is_empty());
        let rev_after_2: u64 = index
            .lock()
            .query_row(
                "SELECT revision FROM mail_index_revision WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rev_after_2, rev_before_2);
    }

    #[test]
    fn reset_pending_flag_backoff_releases_future_retry_timestamps_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let index = SearchIndex::open(&dir.path().join("local.db")).unwrap();
        let msg = MessageRef {
            account_id: "acct1".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid: 100,
        };
        index.mark_auto_read_local(&msg).unwrap();
        let storage = namespace("acct1", 1);
        index
            .lock()
            .execute(
                "UPDATE mail_pending_flags SET next_retry_at = 9999999999999 WHERE account_id = ?1",
                [&storage],
            )
            .unwrap();
        let now_ms = 1_700_000_000_000i64;
        assert!(
            index
                .due_pending_flags("acct1", 1, now_ms)
                .unwrap()
                .is_empty()
        );

        let updated = index
            .reset_pending_flag_backoff("acct1", 1, now_ms)
            .unwrap();
        assert_eq!(updated, 1);
        let due = index.due_pending_flags("acct1", 1, now_ms).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].uid, 100);
    }
}
