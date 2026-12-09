use super::*;

fn seeded(account: &str, epoch: u64, folder: &str, validity: u32, uid: u32, text: &str) -> Summary {
    serde_json::from_value(serde_json::json!({
        "accountId":account,"receiveEpoch":epoch,"folder":folder,"uidValidity":validity,
        "uid":uid,"fromName":"Test","fromAddr":"test@example.test","to":"me@example.test",
        "subject":text,"date":1,"seen":false,"flagged":false,"attachment":false,"recipients":[],"messageId":"<test@example.test>","inReplyTo":"","references":[]
    }))
    .unwrap()
}

fn insert(index: &SearchIndex, mail: &Summary) {
    index
        .upsert_summaries(
            &crate::mail_ref::namespace(&mail.account_id, mail.receive_epoch),
            &mail.folder,
            mail.uid_validity,
            &[mail.clone()],
        )
        .unwrap();
}

#[test]
fn sidebar_counts_never_turn_partial_or_missing_snapshots_into_zero_totals() {
    let index = SearchIndex::in_memory().unwrap();
    let missing = index.sidebar_folder_counts("a", 1, "INBOX").unwrap();
    assert_eq!(missing.total.value, None);
    assert_eq!(missing.starred.value, None);
    let mut mail = seeded("a", 1, "INBOX", 7, 1, "partial");
    mail.flagged = true;
    insert(&index, &mail);
    let partial = index.sidebar_folder_counts("a", 1, "INBOX").unwrap();
    assert_eq!(partial.total.value, Some(1));
    assert!(!partial.total.exact);
    assert_eq!(partial.starred.value, Some(1));
    assert!(!partial.starred.exact);
    assert_eq!(
        index
            .sidebar_folder_counts("a", 2, "INBOX")
            .unwrap()
            .total
            .value,
        None
    );
}

#[test]
fn sidebar_status_totals_work_without_fetching_any_summaries_and_reject_old_generations() {
    let index = SearchIndex::in_memory().unwrap();
    index
        .record_sidebar_status("a", 2, "Archive", 7, 321)
        .unwrap();
    let fresh = index.sidebar_folder_counts("a", 2, "Archive").unwrap();
    assert_eq!(fresh.total.value, Some(321));
    assert!(fresh.total.exact);
    assert_eq!(fresh.starred.value, None);
    index
        .record_sidebar_status("a", 2, "Archive", 8, 0)
        .unwrap();
    assert!(
        index
            .record_sidebar_status("a", 2, "Archive", 7, 321)
            .is_err()
    );
    let empty = index.sidebar_folder_counts("a", 2, "Archive").unwrap();
    assert_eq!(empty.total.value, Some(0));
    assert!(empty.total.exact);
    assert_eq!(
        index
            .sidebar_folder_counts("a", 1, "Archive")
            .unwrap()
            .total
            .value,
        None
    );
}

#[test]
fn sidebar_starred_counts_all_index_rows_beyond_the_first_page() {
    let index = SearchIndex::in_memory().unwrap();
    for uid in 1..=251 {
        let mut mail = seeded("a", 2, "INBOX", 7, uid, "starred");
        mail.flagged = true;
        insert(&index, &mail);
    }
    let key = crate::mail_ref::namespace("a", 2);
    index
        .save_meta(&key, "INBOX", 7, false, 251, 251, 0)
        .unwrap();
    let result = index.sidebar_folder_counts("a", 2, "INBOX").unwrap();
    assert_eq!(result.starred.value, Some(251));
    assert!(result.starred.exact);
    index.invalidate_folder(&key, "INBOX").unwrap();
    assert!(
        !index
            .sidebar_folder_counts("a", 2, "INBOX")
            .unwrap()
            .starred
            .exact
    );
    index.record_snapshot(&key, "INBOX", 8).unwrap();
    assert_eq!(
        index
            .sidebar_folder_counts("a", 2, "INBOX")
            .unwrap()
            .starred
            .value,
        None
    );
}

#[test]
fn sidebar_delayed_status_cannot_overwrite_a_new_local_mail_or_explicit_invalidation() {
    let index = SearchIndex::in_memory().unwrap();
    let token = index.sidebar_status_revision("a", 1, "INBOX").unwrap();
    insert(&index, &seeded("a", 1, "INBOX", 7, 1, "new"));
    assert!(
        !index
            .record_sidebar_status_if_current("a", 1, "INBOX", 7, 0, token)
            .unwrap()
    );
    assert_eq!(
        index
            .sidebar_folder_counts("a", 1, "INBOX")
            .unwrap()
            .total
            .value,
        Some(1)
    );
    let token = index.sidebar_status_revision("a", 1, "INBOX").unwrap();
    index.invalidate_folder("a", "INBOX").unwrap();
    assert!(
        !index
            .record_sidebar_status_if_current("a", 1, "INBOX", 7, 0, token)
            .unwrap()
    );
}

#[test]
fn sidebar_newer_enumeration_rejects_old_status_and_status_invalidates_old_enumeration() {
    let index = SearchIndex::in_memory().unwrap();
    index.record_snapshot("a", "INBOX", 7).unwrap();
    let token = index.sidebar_status_revision("a", 1, "INBOX").unwrap();
    index.save_meta("a", "INBOX", 7, false, 0, 321, 0).unwrap();
    assert!(
        !index
            .record_sidebar_status_if_current("a", 1, "INBOX", 7, 1, token)
            .unwrap()
    );
    let token = index.sidebar_status_revision("a", 1, "INBOX").unwrap();
    assert!(
        index
            .record_sidebar_status_if_current("a", 1, "INBOX", 7, 320, token)
            .unwrap()
    );
    assert_eq!(index.progress("a", "INBOX").unwrap().total, 0);
    assert_eq!(
        index
            .sidebar_folder_counts("a", 1, "INBOX")
            .unwrap()
            .total
            .value,
        Some(320)
    );
    assert_ne!(
        token,
        index.sidebar_status_revision("a", 1, "INBOX").unwrap()
    );
}

#[test]
fn sidebar_attachment_count_has_no_page_limit_and_requires_parsed_coverage() {
    let index = SearchIndex::in_memory().unwrap();
    insert(&index, &seeded("a", 2, "INBOX", 7, 1, "attachments"));
    let key = crate::mail_ref::namespace("a", 2);
    index.save_meta(&key, "INBOX", 7, false, 1, 1, 0).unwrap();
    for part in 0..125 {
        index.lock().execute("INSERT INTO attachment_metadata(account_id,receive_epoch,storage_account,folder,uid_validity,uid,part_id,filename,mime,sender,message_date,item) VALUES('a',2,?1,'INBOX',7,1,?2,'x','text/plain','test',0,'{}')",params![key,part]).unwrap();
    }
    let partial = index.sidebar_folder_counts("a", 2, "INBOX").unwrap();
    assert_eq!(partial.attachments.value, Some(125));
    assert!(!partial.attachments.exact);
    index
        .lock()
        .execute(
            "INSERT INTO attachment_sources VALUES(?1,'INBOX',7,1,'hash',?2)",
            params![key, crate::attachment_index::PARSER_VERSION],
        )
        .unwrap();
    let complete = index.sidebar_folder_counts("a", 2, "INBOX").unwrap();
    assert_eq!(complete.attachments.value, Some(125));
    assert!(complete.attachments.exact);
    index.record_snapshot(&key, "INBOX", 8).unwrap();
    assert_eq!(
        index
            .sidebar_folder_counts("a", 2, "INBOX")
            .unwrap()
            .attachments
            .value,
        None
    );
}

#[test]
fn sidebar_removed_accounts_reject_late_status_writes_in_every_epoch() {
    let index = SearchIndex::in_memory().unwrap();
    index.record_sidebar_status("a", 1, "INBOX", 7, 10).unwrap();
    index.record_sidebar_status("a", 2, "INBOX", 7, 20).unwrap();
    index.remove_account("a").unwrap();
    for epoch in [1, 2] {
        assert_eq!(
            index
                .sidebar_folder_counts("a", epoch, "INBOX")
                .unwrap()
                .total
                .value,
            None
        );
        assert!(
            index
                .record_sidebar_status("a", epoch, "INBOX", 7, 100)
                .is_err()
        );
    }
}

#[test]
fn sidebar_confirmed_batch_removal_updates_total_once_and_keeps_empty_exact() {
    let index = SearchIndex::in_memory().unwrap();
    for uid in [1, 2] {
        insert(&index, &seeded("a", 1, "INBOX", 7, uid, "mail"));
    }
    index.save_meta("a", "INBOX", 7, false, 2, 2, 0).unwrap();
    index.record_sidebar_status("a", 1, "INBOX", 7, 2).unwrap();
    let token = index.sidebar_status_revision("a", 1, "INBOX").unwrap();
    index.remove_uids("a", "INBOX", &[1, 1]).unwrap();
    let remaining = index.sidebar_folder_counts("a", 1, "INBOX").unwrap();
    assert_eq!(remaining.total.value, Some(1));
    assert!(remaining.total.exact);
    assert!(remaining.starred.exact);
    assert!(
        !index
            .record_sidebar_status_if_current("a", 1, "INBOX", 7, 2, token)
            .unwrap()
    );
    index.remove_uids("a", "INBOX", &[1]).unwrap();
    assert_eq!(
        index
            .sidebar_folder_counts("a", 1, "INBOX")
            .unwrap()
            .total
            .value,
        Some(1)
    );
    index.remove_uids("a", "INBOX", &[2]).unwrap();
    let empty = index.sidebar_folder_counts("a", 1, "INBOX").unwrap();
    assert_eq!(empty.total.value, Some(0));
    assert!(empty.total.exact);
}

#[test]
fn sidebar_status_detects_uid_next_turnover_at_constant_total_and_tracks_modseq_delta_need() {
    let index = SearchIndex::in_memory().unwrap();
    let key = crate::mail_ref::namespace("a", 1);
    for uid in [1, 2] {
        insert(&index, &seeded("a", 1, "[Gmail]/All Mail", 9, uid, "mail"));
    }
    index
        .save_meta_with_cursors(
            &key,
            "[Gmail]/All Mail",
            9,
            false,
            2,
            2,
            0,
            Some(3),
            Some(10),
        )
        .unwrap();
    assert!(index.listed(&key, "[Gmail]/All Mail").unwrap().is_some());
    assert!(
        !index
            .folder_needs_delta_sync("a", 1, "[Gmail]/All Mail")
            .unwrap()
    );

    // Case 1: Only HIGHESTMODSEQ increased (flag/label change) -> headers_ready stays intact,
    // while folder_needs_delta_sync becomes true!
    index
        .record_sidebar_status_full("a", 1, "[Gmail]/All Mail", 9, 2, Some(3), Some(14))
        .unwrap();
    assert!(
        index.listed(&key, "[Gmail]/All Mail").unwrap().is_some(),
        "flag-only MODSEQ bump must not discard complete header list"
    );
    assert!(
        index
            .folder_needs_delta_sync("a", 1, "[Gmail]/All Mail")
            .unwrap()
    );

    // Case 2: 1 deleted + 1 arrived -> total stays 2, but uid_next advances 3 -> 4!
    // Must invalidate stale enumeration!
    index
        .record_sidebar_status_full("a", 1, "[Gmail]/All Mail", 9, 2, Some(4), Some(15))
        .unwrap();
    assert!(
        index.listed(&key, "[Gmail]/All Mail").unwrap().is_none(),
        "uid_next advance at constant total must invalidate stale cached list"
    );
}

#[test]
fn sidebar_gmail_projected_folder_counts_and_deduplicated_totals_are_exact() {
    let index = SearchIndex::in_memory().unwrap();
    index
        .save_folders(
            "g",
            1,
            &[
                crate::imap::Folder {
                    path: "INBOX".into(),
                    name: "收件箱".into(),
                    role: "inbox".into(),
                },
                crate::imap::Folder {
                    path: "[Gmail]/All Mail".into(),
                    name: "所有邮件".into(),
                    role: "all".into(),
                },
                crate::imap::Folder {
                    path: "[Gmail]/Important".into(),
                    name: "重要".into(),
                    role: "important".into(),
                },
                crate::imap::Folder {
                    path: "Work".into(),
                    name: "Work".into(),
                    role: "other".into(),
                },
            ],
        )
        .unwrap();
    let key = crate::mail_ref::namespace("g", 1);
    index.record_snapshot(&key, "INBOX", 7).unwrap();
    index.record_snapshot(&key, "[Gmail]/All Mail", 9).unwrap();

    let mut m1_inbox = seeded("g", 1, "INBOX", 7, 1, "dup starred");
    m1_inbox.flagged = true;
    m1_inbox.gm_msgid = Some("7001".into());
    m1_inbox.gm_labels = vec!["\\Inbox".into(), "\\Important".into(), "\\Starred".into()];

    let mut m1_all = seeded("g", 1, "[Gmail]/All Mail", 9, 101, "dup starred");
    m1_all.flagged = true;
    m1_all.gm_msgid = Some("7001".into());
    m1_all.gm_labels = vec!["\\Inbox".into(), "\\Important".into(), "\\Starred".into()];

    let mut m2_all = seeded("g", 1, "[Gmail]/All Mail", 9, 102, "archived work");
    m2_all.flagged = true;
    m2_all.gm_msgid = Some("7002".into());
    m2_all.gm_labels = vec!["\\Starred".into(), "Work".into()];

    index
        .upsert_summaries(&key, "INBOX", 7, &[m1_inbox.clone()])
        .unwrap();
    index.save_meta(&key, "INBOX", 7, true, 1, 1, 1).unwrap();
    index
        .upsert_summaries(
            &key,
            "[Gmail]/All Mail",
            9,
            &[m1_all.clone(), m2_all.clone()],
        )
        .unwrap();
    index
        .save_meta(&key, "[Gmail]/All Mail", 9, true, 2, 2, 2)
        .unwrap();

    let raw_att = b"From: s@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhi\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n%PDF\r\n--x--\r\n";
    index
        .index_full_body(&m1_inbox.message_ref().unwrap(), raw_att)
        .unwrap();
    index
        .index_full_body(&m1_all.message_ref().unwrap(), raw_att)
        .unwrap();
    index
        .index_full_body(
            &m2_all.message_ref().unwrap(),
            b"From: s@example.test\r\nSubject: plain\r\n\r\nno attachment\r\n",
        )
        .unwrap();

    let imp_counts = index
        .sidebar_folder_counts("g", 1, "[Gmail]/Important")
        .unwrap();
    assert_eq!(imp_counts.total.value, Some(1));
    assert!(imp_counts.total.exact);

    let work_counts = index.sidebar_folder_counts("g", 1, "Work").unwrap();
    assert_eq!(work_counts.total.value, Some(1));
    assert_eq!(work_counts.starred.value, Some(1));

    let (starred_total, att_total) = index
        .sidebar_gmail_starred_and_attachment_totals("g", 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        starred_total.value,
        Some(2),
        "starred count must include archived starred mail without double-counting INBOX+All Mail"
    );
    assert!(starred_total.exact);
    assert_eq!(
        att_total.value,
        Some(1),
        "attachment count must deduplicate INBOX + All Mail copies of gm_msgid 7001"
    );
    assert!(att_total.exact);
}

#[test]
fn sidebar_gmail_totals_query_uses_indexed_sibling_and_attachment_source_lookups() {
    let index = SearchIndex::in_memory().unwrap();
    let key = crate::mail_ref::namespace("g", 1);
    let q1_plan: Vec<String> = {
        let conn = index.lock();
        let mut stmt = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT COUNT(*),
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
            )
            .unwrap();
        stmt.query_map(
            params![
                key,
                "[Gmail]/All Mail",
                crate::attachment_index::PARSER_VERSION,
                9u32
            ],
            |r| r.get::<_, String>(3),
        )
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let joined = q1_plan.join("\n");
    assert!(
        joined.contains("USING INDEX mail_index_gm_msgid"),
        "Q1 sibling lookup must use partial index mail_index_gm_msgid, got:\n{joined}"
    );
    assert!(
        joined.contains("sqlite_autoindex_attachment_sources_1 (storage_account=? AND folder=? AND uid_validity=? AND uid=?)"),
        "Q1 must probe attachment_sources by full PK, got:\n{joined}"
    );
    assert!(
        !joined.contains("sqlite_autoindex_attachment_sources_1 (storage_account=?)"),
        "Q1 must never fall back to account-wide scan of attachment_sources, got:\n{joined}"
    );
}

#[test]
fn sidebar_gmail_totals_handles_sibling_parsed_stale_parser_version_empty_gm_msgid_and_trash_exclusion()
 {
    let index = SearchIndex::in_memory().unwrap();
    index
        .save_folders(
            "g",
            1,
            &[
                crate::imap::Folder {
                    path: "INBOX".into(),
                    name: "收件箱".into(),
                    role: "inbox".into(),
                },
                crate::imap::Folder {
                    path: "[Gmail]/All Mail".into(),
                    name: "所有邮件".into(),
                    role: "all".into(),
                },
                crate::imap::Folder {
                    path: "[Gmail]/Trash".into(),
                    name: "已删除".into(),
                    role: "trash".into(),
                },
            ],
        )
        .unwrap();
    let key = crate::mail_ref::namespace("g", 1);
    for (folder, uv) in [("INBOX", 7), ("[Gmail]/All Mail", 9), ("[Gmail]/Trash", 11)] {
        index.record_snapshot(&key, folder, uv).unwrap();
    }

    let raw_att = b"From: s@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhi\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n%PDF\r\n--x--\r\n";

    // 1) gm_msgid=7001: parsed ONLY in INBOX (not All Mail) -> sibling parsed counts & 1 attachment
    let mut m1_in = seeded("g", 1, "INBOX", 7, 1, "m1");
    m1_in.gm_msgid = Some("7001".into());
    let mut m1_all = seeded("g", 1, "[Gmail]/All Mail", 9, 101, "m1");
    m1_all.gm_msgid = Some("7001".into());
    m1_all.flagged = true;

    // 2) gm_msgid=7002: parsed ONLY in All Mail with 1 attachment
    let mut m2_all = seeded("g", 1, "[Gmail]/All Mail", 9, 102, "m2");
    m2_all.gm_msgid = Some("7002".into());

    // 3) gm_msgid=7003: INBOX copy has STALE parser_version=0 -> must NOT count as parsed
    let mut m3_in = seeded("g", 1, "INBOX", 7, 3, "m3");
    m3_in.gm_msgid = Some("7003".into());
    let mut m3_all = seeded("g", 1, "[Gmail]/All Mail", 9, 103, "m3");
    m3_all.gm_msgid = Some("7003".into());

    // 4) empty gm_msgid in both INBOX (parsed) and All Mail (unparsed) -> must NOT cross-match
    let m4_in = seeded("g", 1, "INBOX", 7, 4, "m4");
    let m4_all = seeded("g", 1, "[Gmail]/All Mail", 9, 104, "m4");

    // 5) Trash copy with attachment -> must be excluded from Q2 attachment count
    let mut m5_trash = seeded("g", 1, "[Gmail]/Trash", 11, 5, "m5");
    m5_trash.gm_msgid = Some("7005".into());

    index
        .upsert_summaries(
            &key,
            "INBOX",
            7,
            &[m1_in.clone(), m3_in.clone(), m4_in.clone()],
        )
        .unwrap();
    index.save_meta(&key, "INBOX", 7, true, 3, 3, 3).unwrap();
    index
        .upsert_summaries(
            &key,
            "[Gmail]/All Mail",
            9,
            &[
                m1_all.clone(),
                m2_all.clone(),
                m3_all.clone(),
                m4_all.clone(),
            ],
        )
        .unwrap();
    index
        .save_meta(&key, "[Gmail]/All Mail", 9, true, 4, 4, 4)
        .unwrap();
    index
        .upsert_summaries(&key, "[Gmail]/Trash", 11, &[m5_trash.clone()])
        .unwrap();
    index
        .save_meta(&key, "[Gmail]/Trash", 11, true, 1, 1, 1)
        .unwrap();

    index
        .index_full_body(&m1_in.message_ref().unwrap(), raw_att)
        .unwrap();
    index
        .index_full_body(&m2_all.message_ref().unwrap(), raw_att)
        .unwrap();
    index
        .index_full_body(&m4_in.message_ref().unwrap(), raw_att)
        .unwrap();
    index
        .index_full_body(&m5_trash.message_ref().unwrap(), raw_att)
        .unwrap();
    // Stale parser_version=0 for m3_in
    index
        .lock()
        .execute(
            "INSERT INTO attachment_sources VALUES(?1,'INBOX',7,3,'stale-hash',0)",
            [&key],
        )
        .unwrap();

    let (starred, attachments) = index
        .sidebar_gmail_starred_and_attachment_totals("g", 1)
        .unwrap()
        .unwrap();
    assert_eq!(starred.value, Some(1));
    assert!(starred.exact);
    // Attachments: m1_in (gm:7001) + m2_all (gm:7002) + m4_in (raw:INBOX...) = 3; trash excluded.
    assert_eq!(attachments.value, Some(3));
    assert!(
        !attachments.exact,
        "stale parser_version=0 and empty gm_msgid unparsed row must keep attachments partial"
    );

    // Now parse m3_in at current PARSER_VERSION AND m4_all directly -> exact becomes true!
    index
        .index_full_body(
            &m3_in.message_ref().unwrap(),
            b"From: s@example.test\r\n\r\nplain\r\n",
        )
        .unwrap();
    index
        .index_full_body(
            &m4_all.message_ref().unwrap(),
            b"From: s@example.test\r\n\r\nplain\r\n",
        )
        .unwrap();
    let (_, attachments_after) = index
        .sidebar_gmail_starred_and_attachment_totals("g", 1)
        .unwrap()
        .unwrap();
    assert_eq!(attachments_after.value, Some(3));
    assert!(
        attachments_after.exact,
        "once all All Mail rows or their non-empty gm_msgid siblings are parsed at PARSER_VERSION, total must be exact"
    );
}

#[test]
fn sidebar_status_skips_redundant_write_when_unchanged_but_writes_new_cursors() {
    let index = SearchIndex::in_memory().unwrap();
    let key = crate::mail_ref::namespace("a", 1);
    index
        .record_sidebar_status_full("a", 1, "INBOX", 7, 10, Some(11), Some(100))
        .unwrap();
    index
        .lock()
        .execute(
            "UPDATE mail_sidebar_status SET updated_at = 1234 WHERE account_id=?1 AND folder='INBOX'",
            [&key],
        )
        .unwrap();

    // Identical status (and status omitting optional cursors) must skip rewriting mail_sidebar_status
    index
        .record_sidebar_status_full("a", 1, "INBOX", 7, 10, Some(11), Some(100))
        .unwrap();
    let updated_at: i64 = index
        .lock()
        .query_row(
            "SELECT updated_at FROM mail_sidebar_status WHERE account_id=?1 AND folder='INBOX'",
            [&key],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(updated_at, 1234, "identical STATUS must not rewrite row");

    index
        .record_sidebar_status_full("a", 1, "INBOX", 7, 10, None, None)
        .unwrap();
    let updated_at_2: i64 = index
        .lock()
        .query_row(
            "SELECT updated_at FROM mail_sidebar_status WHERE account_id=?1 AND folder='INBOX'",
            [&key],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        updated_at_2, 1234,
        "STATUS without new uid_next/modseq must not rewrite unchanged status row"
    );

    // Advancing highest_modseq must write the new cursor and update timestamp
    index
        .record_sidebar_status_full("a", 1, "INBOX", 7, 10, Some(11), Some(101))
        .unwrap();
    let (updated_at_3, stored_modseq): (i64, u64) = index
        .lock()
        .query_row(
            "SELECT updated_at, highest_modseq FROM mail_sidebar_status WHERE account_id=?1 AND folder='INBOX'",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored_modseq, 101);
    assert_ne!(updated_at_3, 1234);
}

#[test]
fn sidebar_account_counts_matches_per_folder_and_gmail_totals_bit_for_bit() {
    let index = SearchIndex::in_memory().unwrap();

    // --- Scenario A: Gmail account with plain, projected, duplicate gm_labels, 0-match projected,
    // own-status/own-headers-ready non-projected, Trash, and virtual folders ---
    let gm_catalog = vec![
        crate::imap::Folder {
            path: "INBOX".into(),
            name: "收件箱".into(),
            role: "inbox".into(),
        },
        crate::imap::Folder {
            path: "[Gmail]/All Mail".into(),
            name: "所有邮件".into(),
            role: "all".into(),
        },
        crate::imap::Folder {
            path: "[Gmail]/Important".into(),
            name: "重要".into(),
            role: "important".into(),
        },
        crate::imap::Folder {
            path: "Work".into(),
            name: "Work".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "EmptyLabel".into(),
            name: "EmptyLabel".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "StatusOwned".into(),
            name: "StatusOwned".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "HeadersOwned".into(),
            name: "HeadersOwned".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "[Gmail]/Trash".into(),
            name: "已删除".into(),
            role: "trash".into(),
        },
        crate::imap::Folder {
            path: "__starred".into(),
            name: "星标".into(),
            role: "starred".into(),
        },
    ];
    index.save_folders("g", 1, &gm_catalog).unwrap();
    let gkey = crate::mail_ref::namespace("g", 1);
    for (folder, uv) in [
        ("INBOX", 7),
        ("[Gmail]/All Mail", 9),
        ("HeadersOwned", 12),
        ("[Gmail]/Trash", 11),
    ] {
        index.record_snapshot(&gkey, folder, uv).unwrap();
    }

    let mut m1_in = seeded("g", 1, "INBOX", 7, 1, "inbox dup");
    m1_in.flagged = true;
    m1_in.gm_msgid = Some("9001".into());
    m1_in.gm_labels = vec!["\\Inbox".into(), "\\Important".into(), "\\Starred".into()];

    let mut m1_all = seeded("g", 1, "[Gmail]/All Mail", 9, 101, "all dup");
    m1_all.flagged = true;
    m1_all.gm_msgid = Some("9001".into());
    m1_all.gm_labels = vec!["\\Inbox".into(), "\\Important".into(), "\\Starred".into()];

    let mut m2_all = seeded("g", 1, "[Gmail]/All Mail", 9, 102, "work duplicate labels");
    m2_all.flagged = true;
    m2_all.gm_msgid = Some("9002".into());
    m2_all.gm_labels = vec!["Work".into(), "\\Starred".into()];

    let mut m3_all = seeded("g", 1, "[Gmail]/All Mail", 9, 103, "unparsed work");
    m3_all.gm_msgid = Some("9003".into());
    m3_all.gm_labels = vec!["Work".into(), "StatusOwned".into(), "HeadersOwned".into()];

    let mut m_owned = seeded("g", 1, "HeadersOwned", 12, 1, "local owned");
    m_owned.gm_msgid = Some("9099".into());

    let mut m_trash = seeded("g", 1, "[Gmail]/Trash", 11, 5, "trash");
    m_trash.gm_msgid = Some("9005".into());

    index
        .upsert_summaries(&gkey, "INBOX", 7, &[m1_in.clone()])
        .unwrap();
    index.save_meta(&gkey, "INBOX", 7, true, 1, 1, 1).unwrap();
    index
        .upsert_summaries(
            &gkey,
            "[Gmail]/All Mail",
            9,
            &[m1_all.clone(), m2_all.clone(), m3_all.clone()],
        )
        .unwrap();
    index
        .save_meta(&gkey, "[Gmail]/All Mail", 9, true, 3, 3, 3)
        .unwrap();
    index
        .upsert_summaries(&gkey, "HeadersOwned", 12, &[m_owned.clone()])
        .unwrap();
    index
        .save_meta(&gkey, "HeadersOwned", 12, true, 1, 1, 1)
        .unwrap();
    index
        .upsert_summaries(&gkey, "[Gmail]/Trash", 11, &[m_trash.clone()])
        .unwrap();
    index
        .save_meta(&gkey, "[Gmail]/Trash", 11, true, 1, 1, 1)
        .unwrap();
    // StatusOwned has its own STATUS -> must NOT fall back to Gmail projection!
    index
        .record_sidebar_status("g", 1, "StatusOwned", 15, 42)
        .unwrap();

    // Inject legacy duplicate entries in gm_labels JSON on uid 102 ("Work" repeated twice)
    // to verify (uid, label) deduplication for both message count and attachment count.
    index
        .lock()
        .execute(
            "UPDATE mail_index SET gm_labels = '[\"Work\",\"Work\",\"\\\\Starred\"]'
             WHERE account_id=?1 AND folder='[Gmail]/All Mail' AND uid=102",
            [&gkey],
        )
        .unwrap();

    let raw_two_att = b"From: s@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhi\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n%PDF1\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=b.pdf\r\n\r\n%PDF2\r\n--x--\r\n";
    index
        .index_full_body(&m1_in.message_ref().unwrap(), raw_two_att)
        .unwrap();
    index
        .index_full_body(&m1_all.message_ref().unwrap(), raw_two_att)
        .unwrap();
    index
        .index_full_body(&m2_all.message_ref().unwrap(), raw_two_att)
        .unwrap();
    index
        .index_full_body(&m_trash.message_ref().unwrap(), raw_two_att)
        .unwrap();

    let batched_gm = index.sidebar_account_counts("g", 1, &gm_catalog).unwrap();
    let expected_gm_folders: Vec<crate::sidebar_counts::FolderCounts> = gm_catalog
        .iter()
        .filter(|f| !f.path.starts_with("__"))
        .map(|f| index.sidebar_folder_counts("g", 1, &f.path).unwrap())
        .collect();
    let expected_gm_totals = index
        .sidebar_gmail_starred_and_attachment_totals("g", 1)
        .unwrap();
    assert_eq!(batched_gm.folders, expected_gm_folders);
    assert_eq!(batched_gm.gmail_totals, expected_gm_totals);
    assert!(batched_gm.catalog_complete);

    // Explicitly verify the 3 plan-verifier #9 Point 5 guardrails:
    let work = batched_gm
        .folders
        .iter()
        .find(|f| f.folder == "Work")
        .unwrap();
    assert_eq!(
        work.total.value,
        Some(2),
        "duplicate gm_labels must deduplicate (uid, label)"
    );
    assert_eq!(
        work.attachments.value,
        Some(2),
        "duplicate gm_labels must not double-count attachments"
    );
    assert!(
        !work.attachments.exact,
        "uid 103 unparsed keeps Work attachments partial"
    );

    let empty_lbl = batched_gm
        .folders
        .iter()
        .find(|f| f.folder == "EmptyLabel")
        .unwrap();
    assert_eq!(
        empty_lbl.total.value,
        Some(0),
        "0-match projected folder must be exact 0"
    );
    assert!(empty_lbl.total.exact);
    assert_eq!(empty_lbl.starred.value, Some(0));
    assert!(empty_lbl.starred.exact);
    assert_eq!(empty_lbl.attachments.value, Some(0));
    assert!(empty_lbl.attachments.exact);
    assert_eq!(empty_lbl.uid_validity, Some(9));

    let status_owned = batched_gm
        .folders
        .iter()
        .find(|f| f.folder == "StatusOwned")
        .unwrap();
    assert_eq!(
        status_owned.total.value,
        Some(42),
        "folder with own STATUS must not use Gmail projection"
    );
    assert_eq!(status_owned.uid_validity, Some(15));

    let headers_owned = batched_gm
        .folders
        .iter()
        .find(|f| f.folder == "HeadersOwned")
        .unwrap();
    assert_eq!(
        headers_owned.total.value,
        Some(1),
        "folder with own_headers_ready must not use Gmail projection"
    );
    assert_eq!(headers_owned.uid_validity, Some(12));

    // --- Scenario B: Plain non-Gmail account with complete, empty, partial, status-only,
    // contradicted, and unknown folders ---
    let plain_catalog = vec![
        crate::imap::Folder {
            path: "INBOX".into(),
            name: "收件箱".into(),
            role: "inbox".into(),
        },
        crate::imap::Folder {
            path: "Archive".into(),
            name: "归档".into(),
            role: "archive".into(),
        },
        crate::imap::Folder {
            path: "Empty".into(),
            name: "空".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "Partial".into(),
            name: "部分".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "Contradicted".into(),
            name: "矛盾".into(),
            role: "other".into(),
        },
        crate::imap::Folder {
            path: "Unknown".into(),
            name: "未知".into(),
            role: "other".into(),
        },
    ];
    index.save_folders("p", 2, &plain_catalog).unwrap();
    let pkey = crate::mail_ref::namespace("p", 2);

    let mut p_inbox = seeded("p", 2, "INBOX", 3, 1, "starred");
    p_inbox.flagged = true;
    insert(&index, &p_inbox);
    index.save_meta(&pkey, "INBOX", 3, true, 1, 1, 1).unwrap();
    index
        .index_full_body(&p_inbox.message_ref().unwrap(), raw_two_att)
        .unwrap();

    index
        .record_sidebar_status("p", 2, "Archive", 5, 19)
        .unwrap();

    index.record_snapshot(&pkey, "Empty", 6).unwrap();
    index.save_meta(&pkey, "Empty", 6, true, 0, 0, 0).unwrap();

    let p_partial = seeded("p", 2, "Partial", 8, 1, "half");
    insert(&index, &p_partial);
    index
        .save_meta(&pkey, "Partial", 8, false, 1, 5, 0)
        .unwrap();

    for uid in [1, 2] {
        insert(&index, &seeded("p", 2, "Contradicted", 10, uid, "c"));
    }
    index
        .save_meta(&pkey, "Contradicted", 10, false, 2, 2, 0)
        .unwrap();
    index
        .record_sidebar_status("p", 2, "Contradicted", 10, 1)
        .unwrap();

    let batched_plain = index
        .sidebar_account_counts("p", 2, &plain_catalog)
        .unwrap();
    let expected_plain_folders: Vec<crate::sidebar_counts::FolderCounts> = plain_catalog
        .iter()
        .map(|f| index.sidebar_folder_counts("p", 2, &f.path).unwrap())
        .collect();
    assert_eq!(batched_plain.folders, expected_plain_folders);
    assert_eq!(batched_plain.gmail_totals, None);
    assert!(batched_plain.catalog_complete);
}

#[tokio::test]
async fn sidebar_account_rev_tracks_every_index_mutation_and_ignores_seen_only_and_noops() {
    let index = SearchIndex::in_memory().unwrap();
    let key = crate::mail_ref::namespace("g", 1);

    // 1. save_folders bumps rev
    let r0 = index.sidebar_account_revision("g", 1);
    index
        .save_folders(
            "g",
            1,
            &[
                crate::imap::Folder {
                    path: "INBOX".into(),
                    name: "收件箱".into(),
                    role: "inbox".into(),
                },
                crate::imap::Folder {
                    path: "[Gmail]/All Mail".into(),
                    name: "所有邮件".into(),
                    role: "all".into(),
                },
            ],
        )
        .unwrap();
    let r1 = index.sidebar_account_revision("g", 1);
    assert!(r1 > r0, "save_folders must bump sidebar_account_rev");

    // 2. begin_folder (new) bumps rev; repeated begin_folder with same UV does NOT
    index.record_snapshot(&key, "INBOX", 7).unwrap();
    let r2 = index.sidebar_account_revision("g", 1);
    assert!(r2 > r1, "new folder begin_folder must bump rev");
    index.record_snapshot(&key, "INBOX", 7).unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r2,
        "idempotent begin_folder must not bump rev"
    );

    // 3. upsert_summaries insert bumps rev; identical re-upsert and seen-only upsert do NOT
    let mut m1 = seeded("g", 1, "INBOX", 7, 1, "m1");
    m1.gm_msgid = Some("gm-1".into());
    m1.gm_labels = vec!["\\Inbox".into()];
    index
        .upsert_summaries(&key, "INBOX", 7, &[m1.clone()])
        .unwrap();
    let r3 = index.sidebar_account_revision("g", 1);
    assert!(r3 > r2, "upsert_summaries insert must bump rev");

    index
        .upsert_summaries(&key, "INBOX", 7, &[m1.clone()])
        .unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r3,
        "no-op upsert_summaries must not bump rev"
    );

    let mut m1_seen = m1.clone();
    m1_seen.seen = true;
    index
        .upsert_summaries(&key, "INBOX", 7, &[m1_seen])
        .unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r3,
        "seen-only upsert_summaries must not bump rev"
    );

    // 4. seen-only confirm_source_flags, mark_auto_read_local, update_flags,
    // and update_flag_states_if_current must NOT bump rev
    let src1 = m1.message_ref().unwrap();
    index
        .confirm_source_flags(&src1, Some(false), None)
        .unwrap();
    index.mark_auto_read_local(&src1).unwrap();
    index
        .update_flags(&key, "INBOX", &[(1, false, false)])
        .unwrap();
    let frev = index.flags_revision(&key, "INBOX");
    let (applied, _) = index
        .update_flag_states_if_current(
            &key,
            "INBOX",
            7,
            frev,
            &[crate::imap::FlagState {
                uid: 1,
                seen: true,
                flagged: false,
                gm_msgid: Some("gm-1".into()),
                gm_labels: Some(vec!["\\Inbox".into()]),
            }],
        )
        .unwrap();
    assert!(applied);
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r3,
        "seen-only flag mutations must not bump sidebar_account_rev"
    );

    // 5. flagged change via confirm_source_flags, update_flags, update_flag_states_if_current DO bump
    index.confirm_source_flags(&src1, None, Some(true)).unwrap();
    let r4 = index.sidebar_account_revision("g", 1);
    assert!(r4 > r3, "flagged confirm_source_flags must bump rev");

    index
        .update_flags(&key, "INBOX", &[(1, true, false)])
        .unwrap();
    let r5 = index.sidebar_account_revision("g", 1);
    assert!(r5 > r4, "flagged update_flags must bump rev");

    let frev2 = index.flags_revision(&key, "INBOX");
    index
        .update_flag_states_if_current(
            &key,
            "INBOX",
            7,
            frev2,
            &[crate::imap::FlagState {
                uid: 1,
                seen: true,
                flagged: true,
                gm_msgid: Some("gm-1".into()),
                gm_labels: Some(vec!["\\Inbox".into(), "\\Starred".into(), "Work".into()]),
            }],
        )
        .unwrap();
    let r6 = index.sidebar_account_revision("g", 1);
    assert!(
        r6 > r5,
        "flagged/gm_labels update_flag_states_if_current must bump rev"
    );

    // 6. update_gm_labels_for_source bumps rev
    index
        .update_gm_labels_for_source(&src1, &["Project".into()], &[])
        .unwrap();
    let r7 = index.sidebar_account_revision("g", 1);
    assert!(r7 > r6, "update_gm_labels_for_source must bump rev");

    // 7. upsert_snapshot_summaries sibling flagged update bumps rev
    index.record_snapshot(&key, "[Gmail]/All Mail", 9).unwrap();
    let mut m1_all = seeded("g", 1, "[Gmail]/All Mail", 9, 101, "m1 all");
    m1_all.seen = true;
    m1_all.flagged = true;
    m1_all.gm_msgid = Some("gm-1".into());
    m1_all.gm_labels = vec!["\\Inbox".into(), "\\Starred".into()];
    index
        .upsert_summaries(&key, "[Gmail]/All Mail", 9, &[m1_all.clone()])
        .unwrap();
    // Now unstar All Mail via upsert_snapshot_summaries -> sibling INBOX row flagged flips true -> false!
    let mut m1_all_unstar = m1_all.clone();
    m1_all_unstar.flagged = false;
    m1_all_unstar.gm_labels = vec!["\\Inbox".into()];
    // First make All Mail already have flagged=false without touching INBOX so upsert_summaries itself is a no-op,
    // proving the sibling update in upsert_snapshot_summaries alone bumps sidebar_account_rev!
    index
        .lock()
        .execute(
            "UPDATE mail_index SET flagged=0, gm_labels='[\"\\\\Inbox\"]', summary=?2
             WHERE account_id=?1 AND folder='[Gmail]/All Mail' AND uid=101",
            params![key, serde_json::to_string(&m1_all_unstar).unwrap()],
        )
        .unwrap();
    let r_before_sib = index.sidebar_account_revision("g", 1);
    let all_frev = index.flags_revision(&key, "[Gmail]/All Mail");
    let mut batch = vec![m1_all_unstar];
    index
        .upsert_snapshot_summaries(&key, "[Gmail]/All Mail", 9, Some(all_frev), &mut batch)
        .unwrap();
    let r_after_sib = index.sidebar_account_revision("g", 1);
    assert!(
        r_after_sib > r_before_sib,
        "upsert_snapshot_summaries sibling flagged update must bump rev"
    );

    // 8. index_full_body & index_attachments: bump ONLY when raw hash changes
    let raw_att = b"From: s@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhi\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\n%PDF\r\n--x--\r\n";
    index.index_full_body(&src1, raw_att).unwrap();
    let r_att1 = index.sidebar_account_revision("g", 1);
    assert!(r_att1 > r_after_sib, "first index_full_body must bump rev");
    index.index_full_body(&src1, raw_att).unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r_att1,
        "unchanged hash index_full_body must NOT bump rev"
    );
    index.index_attachments(&src1, raw_att).unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r_att1,
        "unchanged hash index_attachments must NOT bump rev"
    );
    let raw_att2 = b"From: s@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhi2\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=b.pdf\r\n\r\n%PDF2\r\n--x--\r\n";
    index.index_attachments(&src1, raw_att2).unwrap();
    let r_att2 = index.sidebar_account_revision("g", 1);
    assert!(
        r_att2 > r_att1,
        "changed hash index_attachments must bump rev"
    );

    // 9. write_sidebar_status: bump on change, NOT on no-op
    index
        .record_sidebar_status_full("g", 1, "INBOX", 7, 1, Some(2), Some(50))
        .unwrap();
    let r_st1 = index.sidebar_account_revision("g", 1);
    assert!(r_st1 > r_att2, "first write_sidebar_status must bump rev");
    index
        .record_sidebar_status_full("g", 1, "INBOX", 7, 1, Some(2), Some(50))
        .unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r_st1,
        "no-op write_sidebar_status must NOT bump rev"
    );

    // 10. save_meta: body_indexed-only update does NOT bump rev, total/complete change DOES
    index.save_meta(&key, "INBOX", 7, false, 1, 1, 0).unwrap();
    let r_meta1 = index.sidebar_account_revision("g", 1);
    index.save_meta(&key, "INBOX", 7, false, 1, 1, 1).unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r_meta1,
        "body_indexed-only save_meta must not bump rev"
    );
    index.save_meta(&key, "INBOX", 7, true, 1, 1, 1).unwrap();
    let r_meta2 = index.sidebar_account_revision("g", 1);
    assert!(
        r_meta2 > r_meta1,
        "complete change in save_meta must bump rev"
    );

    // 11. remove_gm_copies_except, remove_confirmed, remove_uids, invalidate_folder, upsert
    index
        .remove_gm_copies_except("g", 1, "gm-1", Some("INBOX"))
        .unwrap();
    let r_rm_gm = index.sidebar_account_revision("g", 1);
    assert!(r_rm_gm > r_meta2, "remove_gm_copies_inner must bump rev");

    index.remove_confirmed(&key, "INBOX", 7, 1).unwrap();
    let r_rm_conf = index.sidebar_account_revision("g", 1);
    assert!(r_rm_conf > r_rm_gm, "remove_confirmed must bump rev");

    let m2 = seeded("g", 1, "INBOX", 7, 2, "m2");
    index
        .upsert(&key, "INBOX", 7, &[(m2, "body".into())])
        .unwrap();
    let r_upsert = index.sidebar_account_revision("g", 1);
    assert!(r_upsert > r_rm_conf, "test helper upsert must bump rev");

    index.remove_uids(&key, "INBOX", &[2]).unwrap();
    let r_rm_uids = index.sidebar_account_revision("g", 1);
    assert!(r_rm_uids > r_upsert, "remove_uids must bump rev");

    index.invalidate_folder(&key, "INBOX").unwrap();
    let r_inv = index.sidebar_account_revision("g", 1);
    assert!(r_inv > r_rm_uids, "invalidate_folder must bump rev");

    // 12. index_summaries stale UID DELETE alone bumps rev (isolated from save_meta via index_headers_resilient)
    let server = crate::test_imap::state("IMAP4rev1", &[("Archive", 21)]);
    server
        .lock()
        .unwrap()
        .add("Archive", "From: a@x\r\nSubject: live\r\n\r\nhello", &[]);
    index.record_snapshot(&key, "Archive", 21).unwrap();
    let stale_mail = seeded("g", 1, "Archive", 21, 999, "stale uid");
    let live_mail = seeded("g", 1, "Archive", 21, 1, "live");
    index
        .upsert_summaries(&key, "Archive", 21, &[stale_mail, live_mail])
        .unwrap();
    // Pre-set meta to (complete=false, indexed=1, total=1, body_indexed=0) so save_meta_with_cursors
    // inside index_headers_resilient is a no-op for sidebar counts; ONLY stale UID 999 DELETE bumps rev!
    index
        .save_meta(&key, "Archive", 21, false, 1, 1, 0)
        .unwrap();
    let r_before_stale = index.sidebar_storage_revision(&key);
    index_headers_resilient(
        || {
            let server = server.clone();
            async move { Ok(crate::test_imap::session(server).await) }
        },
        &index,
        &key,
        "Archive",
    )
    .await
    .unwrap();
    let r_after_stale = index.sidebar_storage_revision(&key);
    assert_eq!(
        r_after_stale,
        r_before_stale + 1,
        "stale UID DELETE alone must bump sidebar_account_rev by +1"
    );
    // Running index_headers_resilient again with 0 stale UIDs and unchanged meta/flags must NOT bump rev!
    index_headers_resilient(
        || {
            let server = server.clone();
            async move { Ok(crate::test_imap::session(server).await) }
        },
        &index,
        &key,
        "Archive",
    )
    .await
    .unwrap();
    assert_eq!(
        index.sidebar_storage_revision(&key),
        r_after_stale,
        "no-op index_headers_resilient without stale UIDs must not bump rev"
    );

    // 13. Backfilling gm_msgid from empty to non-empty on a seen-only update DOES bump rev
    let rev_before_gm_backfill = index.sidebar_account_revision("g", 1);
    let arch_frev = index.flags_revision(&key, "Archive");
    index
        .update_flag_states_if_current(
            &key,
            "Archive",
            21,
            arch_frev,
            &[crate::imap::FlagState {
                uid: 1,
                seen: true,
                flagged: false,
                gm_msgid: Some("backfilled-gm-1".into()),
                gm_labels: None,
            }],
        )
        .unwrap();
    assert!(
        index.sidebar_account_revision("g", 1) > rev_before_gm_backfill,
        "backfilling empty gm_msgid to non-empty must bump sidebar_account_rev"
    );

    // 14. Unrelated account mutation never affects account g
    let r_before_other = index.sidebar_account_revision("g", 1);
    index
        .record_sidebar_status("other", 1, "INBOX", 3, 5)
        .unwrap();
    assert_eq!(
        index.sidebar_account_revision("g", 1),
        r_before_other,
        "unrelated account mutation must not bump account g rev"
    );

    // 15. remove_account bumps rev across ALL epochs (including untouched epoch >= 2) and prunes by_storage
    let r_epoch2_before = index.sidebar_account_revision("g", 2);
    assert_eq!(r_epoch2_before, 0);
    index.remove_account("g").unwrap();
    assert!(
        index.sidebar_account_revision("g", 1) > r_before_other,
        "remove_account must bump rev for epoch 1"
    );
    assert!(
        index.sidebar_account_revision("g", 2) > r_epoch2_before,
        "remove_account must also bump rev for untouched epoch >= 2"
    );
    assert!(
        !index
            .sidebar_account_revs
            .lock()
            .unwrap()
            .by_storage
            .keys()
            .any(|k| k == "g" || k.starts_with("g\u{1f}receive:")),
        "remove_account must prune deleted account keys from by_storage"
    );
}
