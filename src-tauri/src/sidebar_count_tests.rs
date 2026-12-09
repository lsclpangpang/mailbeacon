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
            params![key, "[Gmail]/All Mail", crate::attachment_index::PARSER_VERSION, 9u32],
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
fn sidebar_gmail_totals_handles_sibling_parsed_stale_parser_version_empty_gm_msgid_and_trash_exclusion() {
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
        .upsert_summaries(&key, "INBOX", 7, &[m1_in.clone(), m3_in.clone(), m4_in.clone()])
        .unwrap();
    index.save_meta(&key, "INBOX", 7, true, 3, 3, 3).unwrap();
    index
        .upsert_summaries(
            &key,
            "[Gmail]/All Mail",
            9,
            &[m1_all.clone(), m2_all.clone(), m3_all.clone(), m4_all.clone()],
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
        .index_full_body(&m3_in.message_ref().unwrap(), b"From: s@example.test\r\n\r\nplain\r\n")
        .unwrap();
    index
        .index_full_body(&m4_all.message_ref().unwrap(), b"From: s@example.test\r\n\r\nplain\r\n")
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
