//! Generation-scoped sidebar aggregates; no page limit and no network reads.
use super::*;
use crate::{
    mail_ref::namespace,
    sidebar_counts::{Count, FolderCounts},
};

impl SearchIndex {
    pub fn sidebar_status_revision(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
    ) -> Result<(u64, u64)> {
        let key = namespace(account, epoch);
        let revisions = self.revisions.lock().unwrap();
        let revision = self
            .lock()
            .query_row(
                "SELECT revision FROM mail_sidebar_revision WHERE account_id=?1 AND folder=?2",
                params![key, folder],
                |r| r.get::<_, u64>(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok((
            revisions.get(&(key, folder.into())).copied().unwrap_or(0),
            revision,
        ))
    }

    #[allow(dead_code)]
    pub fn record_sidebar_status_if_current(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
        validity: u32,
        total: u32,
        expected: (u64, u64),
    ) -> Result<bool> {
        self.write_sidebar_status(
            account,
            epoch,
            folder,
            validity,
            total,
            None,
            None,
            Some(expected),
        )
    }

    #[allow(dead_code)]
    pub fn record_sidebar_status_full_if_current(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
        validity: u32,
        total: u32,
        uid_next: Option<u32>,
        highest_modseq: Option<u64>,
        expected: (u64, u64),
    ) -> Result<bool> {
        self.write_sidebar_status(
            account,
            epoch,
            folder,
            validity,
            total,
            uid_next,
            highest_modseq,
            Some(expected),
        )
    }

    #[cfg(test)]
    pub fn record_sidebar_status(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
        validity: u32,
        total: u32,
    ) -> Result<()> {
        self.write_sidebar_status(account, epoch, folder, validity, total, None, None, None)
            .map(|_| ())
    }

    #[cfg(test)]
    pub fn record_sidebar_status_full(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
        validity: u32,
        total: u32,
        uid_next: Option<u32>,
        highest_modseq: Option<u64>,
    ) -> Result<()> {
        self.write_sidebar_status(
            account,
            epoch,
            folder,
            validity,
            total,
            uid_next,
            highest_modseq,
            None,
        )
        .map(|_| ())
    }

    fn write_sidebar_status(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
        validity: u32,
        total: u32,
        uid_next: Option<u32>,
        highest_modseq: Option<u64>,
        expected: Option<(u64, u64)>,
    ) -> Result<bool> {
        if validity == 0 {
            anyhow::bail!("服务器未确认文件夹代际");
        }
        let key = namespace(account, epoch);
        let mut revisions = self.revisions.lock().unwrap();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let db_revision = tx
            .query_row(
                "SELECT revision FROM mail_sidebar_revision WHERE account_id=?1 AND folder=?2",
                params![key, folder],
                |r| r.get::<_, u64>(0),
            )
            .optional()?
            .unwrap_or(0);
        let current_revision = (
            revisions
                .get(&(key.clone(), folder.into()))
                .copied()
                .unwrap_or(0),
            db_revision,
        );
        if expected.is_some_and(|v| v != current_revision) {
            return Ok(false);
        }
        let old: Option<(u32, u32, bool, u32, u64)> = tx
            .query_row(
                "SELECT uid_validity,total,complete!=0,uid_next,highest_modseq FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                params![key, folder],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        anyhow::ensure!(
            old.is_none_or(|v| v.0 <= validity),
            "旧文件夹统计任务已过期，请重新同步"
        );
        let changed = old.is_some_and(|v| v.0 != validity);
        let changed_total = old.is_some_and(|v| (v.1 > 0 || v.2) && v.1 != total);
        let changed_uid_next = old.is_some_and(|v| {
            (v.1 > 0 || v.2) && v.3 > 0 && uid_next.is_some_and(|n| n > 0 && n != v.3)
        });
        let changed_modseq =
            old.is_some_and(|v| v.4 > 0 && highest_modseq.is_some_and(|m| m > 0 && m != v.4));
        if old.is_some()
            && !changed
            && !changed_total
            && !changed_uid_next
            && !changed_modseq
        {
            let existing_status: Option<(u32, u32, u32, u64)> = tx
                .query_row(
                    "SELECT uid_validity, total, uid_next, highest_modseq FROM mail_sidebar_status WHERE account_id=?1 AND folder=?2",
                    params![key, folder],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let next_uid_next = uid_next.unwrap_or(0);
            let next_modseq = highest_modseq.unwrap_or(0);
            if let Some((st_uv, st_total, st_next, st_modseq)) = existing_status
                && st_uv == validity
                && st_total == total
                && (next_uid_next == 0 || st_next == next_uid_next)
                && (next_modseq == 0 || st_modseq == next_modseq)
            {
                return Ok(true);
            }
        }
        if changed || changed_total || changed_uid_next {
            *revisions.entry((key.clone(), folder.into())).or_default() += 1;
        }
        if changed {
            tx.execute(
                "DELETE FROM mail_index WHERE account_id=?1 AND folder=?2",
                params![key, folder],
            )?;
            tx.execute(
                "DELETE FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                params![key, folder],
            )?;
        }
        let at = chrono::Utc::now().timestamp_millis();
        if old.is_none() || changed {
            tx.execute(
                "INSERT INTO mail_index_meta(account_id,folder,uid_validity,complete,indexed,total,body_indexed,updated_at,uid_next,highest_modseq)
                 VALUES(?1,?2,?3,0,0,0,0,?4,0,0)",
                params![key, folder, validity, at],
            )?;
        } else if changed_total || changed_uid_next {
            tx.execute(
                "UPDATE mail_index_meta SET complete=0,total=0 WHERE account_id=?1 AND folder=?2",
                params![key, folder],
            )?;
        } else if changed_modseq {
            // Flag/label MODSEQ advanced without changing total/uid_next: keep headers_ready intact
            // so Gmail All Mail projection continues immediately while marking updated_at=0 so
            // freshness/delta sync runs CHANGEDSINCE promptly.
            tx.execute(
                "UPDATE mail_index_meta SET updated_at=0 WHERE account_id=?1 AND folder=?2",
                params![key, folder],
            )?;
        }
        tx.execute(
            "INSERT INTO mail_sidebar_status(account_id,folder,uid_validity,total,updated_at,uid_next,highest_modseq)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(account_id,folder) DO UPDATE SET
                 uid_validity=excluded.uid_validity,
                 total=excluded.total,
                 updated_at=excluded.updated_at,
                 uid_next=CASE WHEN excluded.uid_next > 0 THEN excluded.uid_next ELSE mail_sidebar_status.uid_next END,
                 highest_modseq=CASE WHEN excluded.highest_modseq > 0 THEN excluded.highest_modseq ELSE mail_sidebar_status.highest_modseq END",
            params![
                key,
                folder,
                validity,
                total,
                at,
                uid_next.unwrap_or(0),
                highest_modseq.unwrap_or(0),
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// 检查 `mail_sidebar_status` 观测到的远端状态是否领先于本地 `mail_index_meta`，供后台按需触发增量同步。
    #[allow(dead_code)]
    pub fn folder_needs_delta_sync(&self, account: &str, epoch: u64, folder: &str) -> Result<bool> {
        let key = namespace(account, epoch);
        let conn = self.lock();
        let meta: Option<(u32, bool, u32, u32, u32, u64)> = conn
            .query_row(
                "SELECT uid_validity, complete!=0, total, indexed, uid_next, highest_modseq
                 FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                params![key, folder],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((validity, complete, total, indexed, meta_next, meta_modseq)) = meta else {
            return Ok(true);
        };
        if validity == 0 || !(complete || (total > 0 && indexed == total)) {
            return Ok(true);
        }
        let status: Option<(u32, u32, u32, u64)> = conn
            .query_row(
                "SELECT uid_validity, total, uid_next, highest_modseq
                 FROM mail_sidebar_status WHERE account_id=?1 AND folder=?2",
                params![key, folder],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((st_uv, st_total, st_next, st_modseq)) = status else {
            return Ok(false);
        };
        Ok(st_uv != validity
            || st_total != total
            || (st_next > 0 && meta_next > 0 && st_next != meta_next)
            || (st_modseq > 0 && st_modseq > meta_modseq))
    }

    pub fn sidebar_folder_counts(
        &self,
        account: &str,
        epoch: u64,
        folder: &str,
    ) -> Result<FolderCounts> {
        let key = namespace(account, epoch);
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        let conn: &Connection = &tx;
        let meta: Option<(u32, bool, u64, u64, i64)> = conn
            .query_row(
                "SELECT uid_validity,complete!=0,total,indexed,updated_at FROM mail_index_meta WHERE account_id=?1 AND folder=?2 AND uid_validity>0",
                params![key, folder],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let status: Option<(u64, i64)> = match meta {
            Some((validity, _, _, _, _)) => conn
                .query_row(
                    "SELECT total,updated_at FROM mail_sidebar_status WHERE account_id=?1 AND folder=?2 AND uid_validity=?3",
                    params![key, folder, validity],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            None => None,
        };
        let own_headers_ready = meta.is_some_and(|(_, complete, total, recorded_indexed, _)| {
            complete || (total > 0 && recorded_indexed == total)
        });

        if status.is_none()
            && !own_headers_ready
            && let Some((all_mail, all_uv, label)) =
                query::gmail_projection_for_folder_conn(&conn, &key, folder)?
        {
            let all_at: Option<i64> = conn
                .query_row(
                    "SELECT updated_at FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                    params![key, all_mail],
                    |r| r.get(0),
                )
                .optional()?;
            let (proj_total, proj_flagged, proj_parsed): (u64, u64, u64) = conn.query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(i.flagged = 1), 0),
                        COALESCE(SUM(EXISTS(
                            SELECT 1 FROM attachment_sources s
                            WHERE s.storage_account=i.account_id
                              AND s.folder=i.folder
                              AND s.uid_validity=i.uid_validity
                              AND s.uid=i.uid
                              AND s.parser_version=?5
                        )), 0)
                 FROM mail_index i
                 WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3
                   AND i.gm_labels != ''
                   AND EXISTS (SELECT 1 FROM json_each(i.gm_labels) WHERE value = ?4)",
                params![
                    key,
                    all_mail,
                    all_uv,
                    label,
                    crate::attachment_index::PARSER_VERSION,
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let proj_attachments: u64 = conn.query_row(
                "SELECT COUNT(*) FROM attachment_metadata a
                 JOIN mail_index i
                   ON a.storage_account=i.account_id
                  AND a.folder=i.folder
                  AND a.uid_validity=i.uid_validity
                  AND a.uid=i.uid
                 WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3
                   AND i.gm_labels != ''
                   AND EXISTS (SELECT 1 FROM json_each(i.gm_labels) WHERE value = ?4)",
                params![key, all_mail, all_uv, label],
                |r| r.get(0),
            )?;
            return Ok(FolderCounts {
                folder: folder.into(),
                uid_validity: Some(all_uv),
                total: Count::exact(proj_total, all_at),
                starred: Count::exact(proj_flagged, all_at),
                attachments: if proj_total == 0 || proj_parsed == proj_total {
                    Count::exact(proj_attachments, all_at)
                } else {
                    Count::partial(proj_attachments, all_at)
                },
            });
        }

        let Some((validity, complete, total, recorded_indexed, at)) = meta else {
            return Ok(FolderCounts::unknown(folder));
        };
        let (indexed, flagged, parsed): (u64, u64, u64) = conn.query_row(
            "SELECT COUNT(*),COALESCE(SUM(i.flagged=1),0),COALESCE(SUM(EXISTS(SELECT 1 FROM attachment_sources s WHERE s.storage_account=i.account_id AND s.folder=i.folder AND s.uid_validity=i.uid_validity AND s.uid=i.uid AND s.parser_version=?4)),0) FROM mail_index i WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3",
            params![key, folder, validity, crate::attachment_index::PARSER_VERSION],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let attachments: u64 = conn.query_row(
            "SELECT COUNT(*) FROM attachment_metadata a JOIN mail_index i ON a.storage_account=i.account_id AND a.folder=i.folder AND a.uid_validity=i.uid_validity AND a.uid=i.uid WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?3",
            params![key, folder, validity],
            |r| r.get(0),
        )?;
        let headers_complete = (complete || (total > 0 && recorded_indexed == total))
            && indexed == total
            && status.is_none_or(|s| s.0 == total);
        let total_count = if let Some((value, snapshot_at)) = status {
            Count::exact(value, Some(snapshot_at))
        } else if (total > 0 || complete) && indexed <= total {
            Count::exact(total, Some(at))
        } else {
            Count::partial(indexed, Some(at))
        };
        let empty = status.is_some_and(|s| s.0 == 0) || (complete && total == 0 && indexed == 0);
        let contradicted = status.is_some_and(|s| s.0 < indexed);
        Ok(FolderCounts {
            folder: folder.into(),
            uid_validity: Some(validity),
            total: total_count,
            starred: if empty {
                Count::exact(0, status.map(|s| s.1).or(Some(at)))
            } else if contradicted {
                Count::unknown()
            } else if headers_complete {
                Count::exact(flagged, Some(at))
            } else {
                Count::partial(flagged, Some(at))
            },
            attachments: if empty {
                Count::exact(0, status.map(|s| s.1).or(Some(at)))
            } else if contradicted {
                Count::unknown()
            } else if headers_complete && parsed == indexed {
                Count::exact(attachments, Some(at))
            } else {
                Count::partial(attachments, Some(at))
            },
        })
    }

    /// 当 Gmail `All Mail` 已完整索引时，返回按 `gm_msgid` 去重后的全账号 `(starred, attachments)` 侧栏计数。
    #[allow(dead_code)]
    pub fn sidebar_gmail_starred_and_attachment_totals(
        &self,
        account: &str,
        epoch: u64,
    ) -> Result<Option<(Count, Count)>> {
        let key = namespace(account, epoch);
        let conn = self.read_lock();
        let tx = conn.unchecked_transaction()?;
        let conn: &Connection = &tx;
        let Some((all_mail, all_uv)) = query::gmail_all_mail_source_conn(&conn, &key)? else {
            return Ok(None);
        };
        let at: Option<i64> = conn
            .query_row(
                "SELECT updated_at FROM mail_index_meta WHERE account_id=?1 AND folder=?2",
                params![key, all_mail],
                |r| r.get(0),
            )
            .optional()?;
        let (total, starred, parsed): (u64, u64, u64) = conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(i.flagged = 1), 0),
                    COALESCE(SUM(
                        EXISTS(
                            SELECT 1 FROM attachment_sources s
                            WHERE s.storage_account = i.account_id
                              AND s.folder = i.folder
                              AND s.uid_validity = i.uid_validity
                              AND s.uid = i.uid
                              AND s.parser_version = ?3
                        )
                        OR (i.gm_msgid != '' AND EXISTS(
                            SELECT 1 FROM mail_index sib
                            JOIN attachment_sources s
                              ON s.storage_account = sib.account_id
                             AND s.folder = sib.folder
                             AND s.uid_validity = sib.uid_validity
                             AND s.uid = sib.uid
                             AND s.parser_version = ?3
                            WHERE sib.account_id = i.account_id
                              AND sib.gm_msgid = i.gm_msgid
                              AND sib.gm_msgid != ''
                              AND NOT (sib.folder = i.folder AND sib.uid = i.uid)
                        ))
                    ), 0)
             FROM mail_index i
             WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity=?4",
            params![
                key,
                all_mail,
                crate::attachment_index::PARSER_VERSION,
                all_uv
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let attachments: u64 = conn.query_row(
            "SELECT COUNT(*) FROM (
                SELECT DISTINCT
                    CASE WHEN i.gm_msgid != '' THEN 'gm:' || i.gm_msgid
                         ELSE 'raw:' || a.folder || char(31) || a.uid_validity || char(31) || a.uid
                    END AS dedup_key,
                    a.part_id
                FROM attachment_metadata a
                JOIN mail_index i
                  ON a.storage_account=i.account_id
                 AND a.folder=i.folder
                 AND a.uid_validity=i.uid_validity
                 AND a.uid=i.uid
                JOIN mail_index_meta m
                  ON i.account_id=m.account_id
                 AND i.folder=m.folder
                 AND i.uid_validity=m.uid_validity
                LEFT JOIN mail_folder_snapshot fs
                  ON fs.account_id=a.storage_account
                 AND fs.folder=a.folder
                WHERE a.storage_account=?1
                  AND COALESCE(fs.role, 'other') NOT IN ('trash', 'junk')
            )",
            [&key],
            |r| r.get(0),
        )?;
        let starred_count = Count::exact(starred, at);
        let attachment_count = if total == 0 || parsed == total {
            Count::exact(attachments, at)
        } else {
            Count::partial(attachments, at)
        };
        Ok(Some((starred_count, attachment_count)))
    }
}
