use super::*;

#[test]
fn exact_summary_reads_partial_catalog_without_rebinding_old_identity() {
    let index = SearchIndex::in_memory().unwrap();
    let mut mail = seeded("a", 2, "INBOX", 4, 1, "anchor");
    mail.message_id = "source@example.test".into();
    insert(&index, &mail);
    let source = mail.message_ref().unwrap();
    let stored = index.snapshot_summary(&source).unwrap();
    assert_eq!(stored.message_id, "source@example.test");
    assert_eq!(stored.message_ref().unwrap(), source);
    let mut old = source.clone();
    old.receive_epoch = 1;
    assert!(index.snapshot_summary(&old).is_err());
    index
        .record_snapshot(&crate::mail_ref::namespace("a", 2), "INBOX", 8)
        .unwrap();
    assert!(index.snapshot_summary(&source).is_err());
}

#[test]
fn productivity_migration_creates_persistent_views_without_taking_contacts_version() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    let connection = Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);
    let index = SearchIndex::open(&path).unwrap();
    let count: i64 = index.lock().query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('saved_views','attachment_metadata')", [], |r| r.get(0)).unwrap();
    assert_eq!(
        count, 2,
        "saved views and parsed attachment metadata must survive restart"
    );
    let version: i64 = index
        .lock()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 77);
}

#[test]
fn productivity_migration_failure_rolls_back_new_tables_and_preserves_existing_data() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA user_version=77;CREATE TABLE existing_user_data(value TEXT);INSERT INTO existing_user_data VALUES('keep');CREATE TABLE productivity_migrations(name TEXT PRIMARY KEY);CREATE TRIGGER fail_attachment_migration BEFORE INSERT ON productivity_migrations WHEN NEW.name='attachment-metadata-v1' BEGIN SELECT RAISE(ABORT,'injected migration fault');END;").unwrap();
    assert!(SearchIndex::open(&path).is_err());
    let count:i64=db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('saved_views','attachment_metadata','attachment_sources')",[],|r|r.get(0)).unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        db.query_row("SELECT value FROM existing_user_data", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "keep"
    );
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        77
    );
}

#[test]
fn deleted_catalog_folder_is_not_rebound_to_stale_index_or_same_name_other_account() {
    let index = SearchIndex::in_memory().unwrap();
    let old = seeded("a", 1, "Archive", 1, 1, "old");
    insert(&index, &old);
    index
        .save_folders(
            "a",
            1,
            &[crate::imap::Folder {
                path: "Renamed".into(),
                name: "Archive".into(),
                role: "archive".into(),
            }],
        )
        .unwrap();
    index
        .save_folders(
            "b",
            1,
            &[crate::imap::Folder {
                path: "Archive".into(),
                name: "Archive".into(),
                role: "archive".into(),
            }],
        )
        .unwrap();
    assert!(!index.catalog_contains(&target("a", 1, "Archive")).unwrap());
    assert!(index.catalog_contains(&target("b", 1, "Archive")).unwrap());
    assert_eq!(
        index
            .catalog_folders("a", 1)
            .unwrap()
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["Renamed"]
    );
}

#[test]
fn saved_search_can_sort_condition_only_results_oldest_first() {
    let index = SearchIndex::in_memory().unwrap();
    insert(&index, &seeded("a", 1, "INBOX", 1, 10, "first"));
    insert(&index, &seeded("a", 1, "INBOX", 2, 20, "second"));
    let request: SearchRequest = serde_json::from_value(serde_json::json!({
        "query":"", "targets":[{"accountId":"a","receiveEpoch":1,"folder":"INBOX"}],
        "sort":"dateAsc", "pageSize":10
    }))
    .unwrap();
    let page = index.search_page(&request).unwrap();
    assert_eq!(
        page.items.iter().map(|m| m.uid).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[test]
fn complete_mime_indexing_records_attachment_metadata_for_the_exact_source() {
    let index = SearchIndex::in_memory().unwrap();
    let mail = seeded("a", 1, "INBOX", 1, 10, "file");
    insert(&index, &mail);
    let raw = b"From: sender@example.test\r\nSubject: file\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nhello\r\n--x\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=one.png\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--x--\r\n";
    index
        .index_full_body(&mail.message_ref().unwrap(), raw)
        .unwrap();
    let table: bool = index
        .lock()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='attachment_metadata')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        table,
        "full MIME parsing must feed durable attachment metadata"
    );
    let count: i64 = index.lock().query_row("SELECT COUNT(*) FROM attachment_metadata WHERE account_id='a' AND receive_epoch=1 AND folder='INBOX' AND uid_validity=7 AND uid=1", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
}

#[test]
fn attachment_index_persists_paginates_and_invalidates_old_content_cursors() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    let raw=b"From: sender@example.test\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nbody\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=same.pdf\r\n\r\n%PDF-1.4\r\n--x--\r\n";
    {
        let index = SearchIndex::open(&path).unwrap();
        for uid in 1..=205 {
            let mail = seeded("a", 1, "INBOX", uid, 42, "file");
            insert(&index, &mail);
            index
                .index_full_body(&mail.message_ref().unwrap(), raw)
                .unwrap();
        }
        let other = seeded("a", 2, "INBOX", 1, 42, "new endpoint");
        insert(&index, &other);
        index
            .index_full_body(&other.message_ref().unwrap(), raw)
            .unwrap();
    }
    let index = SearchIndex::open(&path).unwrap();
    let mut request = crate::attachment_index::Query {
        targets: vec![target("a", 1, "INBOX")],
        page_size: 37,
        ..Default::default()
    };
    let mut seen = std::collections::HashSet::new();
    loop {
        let page = index.attachment_page(&request).unwrap();
        assert_eq!(page.coverage[0].parsed_messages, 205);
        assert_eq!(page.coverage[0].attachment_count, 205);
        for item in &page.items {
            assert_eq!(item.reference.source.receive_epoch, 1);
            assert!(seen.insert(item.reference.source.uid));
        }
        if !page.has_more {
            break;
        }
        request.cursor = page.next_cursor;
    }
    assert_eq!(seen.len(), 205);
    request.cursor = None;
    let first = index.attachment_page(&request).unwrap();
    request.cursor = first.next_cursor;
    let source = seeded("a", 1, "INBOX", 1, 42, "file")
        .message_ref()
        .unwrap();
    let mut changed = raw.to_vec();
    changed.extend_from_slice(b"new raw");
    index.index_attachments(&source, &changed).unwrap();
    assert!(index.attachment_page(&request).is_err());
    index.remove_account("a").unwrap();
    request.cursor = None;
    assert!(index.attachment_page(&request).unwrap().items.is_empty());
    assert!(index.index_attachments(&source, raw).is_err());
}

#[test]
fn attachment_metadata_does_not_invent_unparsed_files_or_include_old_uidvalidity() {
    let index = SearchIndex::in_memory().unwrap();
    let mut mail = seeded("a", 1, "INBOX", 1, 1, "summary only");
    mail.attachment = true;
    insert(&index, &mail);
    let q = crate::attachment_index::Query {
        targets: vec![target("a", 1, "INBOX")],
        ..Default::default()
    };
    let page = index.attachment_page(&q).unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.coverage[0].indexed_messages, 1);
    assert_eq!(page.coverage[0].parsed_messages, 0);
    index.record_snapshot("a", "INBOX", 8).unwrap();
    assert!(
        index
            .index_attachments(&mail.message_ref().unwrap(), b"Subject: stale\r\n\r\nbody")
            .is_err()
    );
}

fn seeded(account: &str, epoch: u64, folder: &str, uid: u32, date: i64, text: &str) -> Summary {
    Summary {
        account_id: account.into(),
        receive_epoch: epoch,
        uid_validity: 7,
        folder: folder.into(),
        uid,
        date,
        subject: text.into(),
        ..Default::default()
    }
}
fn target(account: &str, epoch: u64, folder: &str) -> SearchTarget {
    SearchTarget {
        account_id: account.into(),
        receive_epoch: epoch,
        folder: folder.into(),
    }
}
fn insert(index: &SearchIndex, mail: &Summary) {
    let account = crate::mail_ref::namespace(&mail.account_id, mail.receive_epoch);
    index
        .upsert_summaries(&account, &mail.folder, 7, &[mail.clone()])
        .unwrap();
    index
        .save_meta(&account, &mail.folder, 7, false, 1, 1, 0)
        .unwrap();
}
fn request(targets: Vec<SearchTarget>) -> SearchRequest {
    SearchRequest {
        targets,
        query: "needle".into(),
        page_size: 37,
        ..Default::default()
    }
}

#[test]
fn scoped_results_are_epoch_bound_and_paginate_more_than_two_thousand_equal_dates() {
    let index = SearchIndex::in_memory().unwrap();
    for uid in 1..=2105 {
        insert(&index, &seeded("a", 1, "INBOX", uid, 42, "needle"));
    }
    insert(
        &index,
        &seeded("a", 2, "INBOX", 9999, 42, "needle new endpoint"),
    );
    insert(&index, &seeded("b", 1, "Sent", 4, 42, "needle"));
    insert(&index, &seeded("b", 1, "Trash", 5, 42, "needle"));
    let mut q = request(vec![target("a", 1, "INBOX"), target("b", 1, "Sent")]);
    let mut found = Vec::new();
    loop {
        let page = index.search_page(&q).unwrap();
        found.extend(
            page.items
                .iter()
                .map(|m| (m.account_id.clone(), m.folder.clone(), m.uid)),
        );
        assert!(
            page.items
                .iter()
                .all(|m| m.receive_epoch == 1 && m.uid_validity == 7)
        );
        if !page.has_more {
            assert!(page.next_cursor.is_none());
            break;
        }
        q.cursor = page.next_cursor;
    }
    assert_eq!(found.len(), 2106);
    assert_eq!(
        found.iter().collect::<std::collections::HashSet<_>>().len(),
        2106
    );
}

#[test]
fn cursor_rejects_new_queries_or_changed_index_instead_of_losing_rows() {
    let index = SearchIndex::in_memory().unwrap();
    insert(&index, &seeded("a", 1, "INBOX", 1, 1, "needle"));
    insert(&index, &seeded("a", 1, "INBOX", 2, 2, "needle"));
    let mut q = request(vec![target("a", 1, "INBOX")]);
    q.page_size = 1;
    q.cursor = index.search_page(&q).unwrap().next_cursor;
    let mut other = q.clone();
    other.query = "different".into();
    assert!(index.search_page(&other).is_err());
    insert(&index, &seeded("a", 1, "INBOX", 3, 3, "needle"));
    assert!(index.search_page(&q).is_err());
}

#[test]
fn full_cached_body_is_searchable_after_prefix_and_skipped_is_never_full() {
    let index = SearchIndex::in_memory().unwrap();
    let mail = seeded("a", 1, "INBOX", 1, 1, "long mail");
    insert(&index, &mail);
    let mut raw = b"From: sender@example.test\r\nSubject: long mail\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n".to_vec();
    raw.extend(vec![b'x'; 20_000]);
    raw.extend_from_slice(b" unique-tail-needle");
    index
        .index_full_body(&mail.message_ref().unwrap(), &raw)
        .unwrap();
    let mut q = request(vec![target("a", 1, "INBOX")]);
    q.query = "unique-tail-needle".into();
    let page = index.search_page(&q).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.coverage[0].full, 1);
    let other = seeded("a", 1, "INBOX", 2, 2, "second");
    insert(&index, &other);
    index.skip_body("a", "INBOX", 7, 2).unwrap();
    let page = index.search_page(&q).unwrap();
    assert_eq!(page.coverage[0].full, 1);
    assert_eq!(page.coverage[0].skipped, 1);
    assert!(
        index
            .index_full_body(
                &crate::mail_ref::MessageRef {
                    uid_validity: 8,
                    ..mail.message_ref().unwrap()
                },
                &raw
            )
            .is_err()
    );
}

#[test]
fn offline_snapshot_returns_partial_headers_and_persisted_folder_catalog() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    {
        let index = SearchIndex::open(&path).unwrap();
        insert(&index, &seeded("a", 1, "Archive", 1, 1, "needle"));
        index.save_meta("a", "Archive", 7, false, 1, 99, 0).unwrap();
        index
            .save_folders(
                "a",
                1,
                &[crate::imap::Folder {
                    path: "Archive".into(),
                    name: "归档".into(),
                    role: "archive".into(),
                }],
            )
            .unwrap();
    }
    let index = SearchIndex::open(&path).unwrap();
    assert_eq!(index.saved_folders("a", 1).unwrap()[0].name, "归档");
    assert!(index.saved_folders("a", 2).unwrap().is_empty());
    let page = index
        .snapshot_page(&target("a", 1, "Archive"), None, 20)
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.coverage[0].total, Some(99));
    assert_eq!(page.coverage[0].indexed, 1);
}

#[test]
fn late_old_generation_summary_cannot_replace_reconnected_mailbox() {
    let index = SearchIndex::in_memory().unwrap();
    let mut mail = seeded("a", 1, "INBOX", 42, 1, "old");
    insert(&index, &mail);
    index.record_snapshot("a", "INBOX", 8).unwrap();
    mail.uid_validity = 8;
    mail.subject = "new".into();
    index
        .upsert_summaries("a", "INBOX", 8, &[mail.clone()])
        .unwrap();
    assert!(
        index
            .upsert_summaries("a", "INBOX", 7, &[seeded("a", 1, "INBOX", 42, 1, "old")])
            .is_err()
    );
    index.save_meta("a", "INBOX", 7, true, 1, 1, 1).unwrap();
    let page = index
        .snapshot_page(&target("a", 1, "INBOX"), None, 100)
        .unwrap();
    assert_eq!(page.items[0].uid_validity, 8);
    assert_eq!(page.items[0].subject, "new");
}

#[test]
fn account_removal_clears_every_epoch_and_blocks_late_index_and_catalog_writes() {
    let index = SearchIndex::in_memory().unwrap();
    let folders = vec![crate::imap::Folder {
        path: "INBOX".into(),
        name: "Inbox".into(),
        role: "inbox".into(),
    }];
    for epoch in [1, 2, 3] {
        insert(&index, &seeded("a", epoch, "INBOX", 1, 1, "needle"));
        index.save_folders("a", epoch, &folders).unwrap();
    }
    insert(&index, &seeded("ab", 2, "INBOX", 1, 1, "needle other"));
    index.remove_account("a").unwrap();
    for epoch in [1, 2, 3] {
        let storage = crate::mail_ref::namespace("a", epoch);
        assert!(
            index
                .search_page(&request(vec![target("a", epoch, "INBOX")]))
                .unwrap()
                .items
                .is_empty()
        );
        assert!(index.saved_folders("a", epoch).unwrap().is_empty());
        assert!(index.folder_validity(&storage, "INBOX").unwrap().is_none());
        assert!(
            index
                .upsert_summaries(
                    &storage,
                    "INBOX",
                    7,
                    &[seeded("a", epoch, "INBOX", 2, 2, "late")]
                )
                .is_err()
        );
        assert!(
            index
                .save_meta(&storage, "INBOX", 7, true, 2, 2, 2)
                .is_err()
        );
        assert!(index.save_folders("a", epoch, &folders).is_err());
    }
    assert!(
        index.save_folders("a", 4, &folders).is_err(),
        "a delayed future namespace must also be blocked"
    );
    assert_eq!(
        index
            .search_page(&request(vec![target("ab", 2, "INBOX")]))
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn legacy_mail_index_backfills_unified_columns_idempotently_on_open() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    {
        let raw_db = Connection::open(&path).unwrap();
        raw_db
            .execute_batch(
                "CREATE TABLE mail_index (
                    account_id TEXT NOT NULL,
                    folder TEXT NOT NULL,
                    uid INTEGER NOT NULL,
                    uid_validity INTEGER NOT NULL DEFAULT 0,
                    date INTEGER NOT NULL DEFAULT 0,
                    summary TEXT NOT NULL,
                    haystack TEXT NOT NULL DEFAULT '',
                    has_body INTEGER NOT NULL DEFAULT 0,
                    encoding_fixed INTEGER NOT NULL DEFAULT 1,
                    PRIMARY KEY (account_id, folder, uid)
                );
                CREATE TABLE mail_index_meta (
                    account_id TEXT NOT NULL,
                    folder TEXT NOT NULL,
                    uid_validity INTEGER NOT NULL DEFAULT 0,
                    complete INTEGER NOT NULL DEFAULT 0,
                    indexed INTEGER NOT NULL DEFAULT 0,
                    total INTEGER NOT NULL DEFAULT 0,
                    body_indexed INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (account_id, folder)
                );",
            )
            .unwrap();
        let legacy_json = serde_json::json!({
            "accountId": "a",
            "receiveEpoch": 1,
            "uidValidity": 7,
            "folder": "INBOX",
            "uid": 10,
            "fromName": "Alice",
            "fromAddr": "alice@example.test",
            "to": "me@example.test",
            "subject": "Legacy Row",
            "date": 1000,
            "seen": true,
            "flagged": true,
            "attachment": false,
            "recipients": [],
            "messageId": "legacy-mid@example.test",
            "inReplyTo": "",
            "references": [],
            "gmMsgid": "1817492038471928374",
            "gmThrid": "1817492038471900001",
            "gmLabels": ["\\Inbox", "\\Starred"]
        })
        .to_string();
        raw_db
            .execute(
                "INSERT INTO mail_index VALUES('a','INBOX',10,7,1000,?1,'legacy row',0,1)",
                [legacy_json],
            )
            .unwrap();
    }

    let index = SearchIndex::open(&path).unwrap();
    let row: (i64, i64, String, String, String, String) = index
        .lock()
        .query_row(
            "SELECT seen, flagged, message_id, gm_msgid, gm_thrid, gm_labels
             FROM mail_index WHERE account_id='a' AND folder='INBOX' AND uid=10",
            [],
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
        .unwrap();
    assert_eq!(row.0, 1);
    assert_eq!(row.1, 1);
    assert_eq!(row.2, "legacy-mid@example.test");
    assert_eq!(row.3, "1817492038471928374");
    assert_eq!(row.4, "1817492038471900001");
    assert_eq!(row.5, "[\"\\\\Inbox\",\"\\\\Starred\"]");
    drop(index);

    // Reopening must be idempotent
    let reopened = SearchIndex::open(&path).unwrap();
    assert_eq!(reopened.count("a", "INBOX").unwrap(), 1);
}

#[test]
fn gmail_label_projection_serves_important_sent_custom_and_starred_with_true_all_mail_identity() {
    let index = SearchIndex::in_memory().unwrap();
    let folders = vec![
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
            path: "[Gmail]/Sent Mail".into(),
            name: "已发送".into(),
            role: "sent".into(),
        },
        crate::imap::Folder {
            path: "[Gmail]/Trash".into(),
            name: "已删除".into(),
            role: "trash".into(),
        },
        crate::imap::Folder {
            path: "Work".into(),
            name: "Work".into(),
            role: "other".into(),
        },
    ];
    index.save_folders("g", 1, &folders).unwrap();
    let storage = crate::mail_ref::namespace("g", 1);
    index
        .record_snapshot(&storage, "[Gmail]/All Mail", 9)
        .unwrap();
    let mk =
        |uid: u32, date: i64, subject: &str, flagged: bool, gm: &str, labels: &[&str]| Summary {
            account_id: "g".into(),
            receive_epoch: 1,
            folder: "[Gmail]/All Mail".into(),
            uid_validity: 9,
            uid,
            date,
            subject: subject.into(),
            flagged,
            gm_msgid: Some(gm.into()),
            gm_labels: labels.iter().map(|l| l.to_string()).collect(),
            ..Default::default()
        };
    index
        .upsert_summaries(
            &storage,
            "[Gmail]/All Mail",
            9,
            &[
                mk(
                    101,
                    1000,
                    "archived work",
                    true,
                    "10001",
                    &["\\Important", "\\Starred", "Work"],
                ),
                mk(
                    102,
                    2000,
                    "sent report",
                    false,
                    "10002",
                    &["\\Sent", "Work"],
                ),
                mk(
                    103,
                    3000,
                    "today inbox",
                    false,
                    "10003",
                    &["\\Inbox", "\\Important"],
                ),
            ],
        )
        .unwrap();
    index
        .save_meta(&storage, "[Gmail]/All Mail", 9, false, 3, 3, 0)
        .unwrap();

    assert_eq!(
        index.gmail_all_mail_source("g", 1).unwrap(),
        Some(("[Gmail]/All Mail".into(), 9))
    );

    // Important projection via snapshot_page AND listed_with_revision keeps true All Mail MessageRef
    let imp_page = index
        .snapshot_page(&target("g", 1, "[Gmail]/Important"), None, 50)
        .unwrap();
    assert!(imp_page.headers_complete);
    assert!(imp_page.flags_revision.is_some());
    assert_eq!(
        imp_page
            .items
            .iter()
            .map(|m| (m.folder.as_str(), m.uid_validity, m.uid))
            .collect::<Vec<_>>(),
        vec![("[Gmail]/All Mail", 9, 103), ("[Gmail]/All Mail", 9, 101)]
    );

    let (work_listed, _) = index
        .listed_with_revision(&storage, "Work")
        .unwrap()
        .unwrap();
    assert_eq!(
        work_listed.iter().map(|m| m.uid).collect::<Vec<_>>(),
        vec![102, 101]
    );
    assert_eq!(work_listed[0].folder, "[Gmail]/All Mail");

    // Virtual __starred view finds starred archived mail from All Mail
    let (starred, _) = index
        .listed_virtual("g", 1, "__starred", &folders)
        .unwrap()
        .unwrap();
    assert_eq!(starred.len(), 1);
    assert_eq!(starred[0].uid, 101);

    // Trash is NEVER projected from All Mail
    assert!(index.listed(&storage, "[Gmail]/Trash").unwrap().is_none());
}

#[test]
fn search_and_attachment_queries_deduplicate_gmail_gm_msgid_preferring_inbox_while_preserving_standard_imap()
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
            ],
        )
        .unwrap();
    let gm_storage = crate::mail_ref::namespace("g", 1);
    let raw_att = b"From: s@example.test\r\nSubject: quarterly invoice\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nquarterly invoice body\r\n--b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=inv.pdf\r\n\r\n%PDF-1.4\r\n--b--\r\n";

    let mut inbox_copy = seeded("g", 1, "INBOX", 12, 5000, "quarterly invoice");
    inbox_copy.gm_msgid = Some("999000111".into());
    inbox_copy.gm_labels = vec!["\\Inbox".into()];
    insert(&index, &inbox_copy);
    index
        .index_full_body(&inbox_copy.message_ref().unwrap(), raw_att)
        .unwrap();

    let mut all_copy = seeded("g", 1, "[Gmail]/All Mail", 812, 5000, "quarterly invoice");
    all_copy.uid_validity = 9;
    all_copy.gm_msgid = Some("999000111".into());
    all_copy.gm_labels = vec!["\\Inbox".into()];
    index
        .record_snapshot(&gm_storage, "[Gmail]/All Mail", 9)
        .unwrap();
    index
        .upsert_summaries(&gm_storage, "[Gmail]/All Mail", 9, &[all_copy.clone()])
        .unwrap();
    index
        .save_meta(&gm_storage, "[Gmail]/All Mail", 9, true, 1, 1, 1)
        .unwrap();
    index
        .index_full_body(&all_copy.message_ref().unwrap(), raw_att)
        .unwrap();

    let gm_search = index
        .search_page(&SearchRequest {
            query: "quarterly".into(),
            targets: vec![target("g", 1, "INBOX"), target("g", 1, "[Gmail]/All Mail")],
            page_size: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        gm_search.items.len(),
        1,
        "Gmail duplicate copies across INBOX and All Mail must deduplicate to 1"
    );
    assert_eq!(gm_search.items[0].folder, "INBOX");
    assert!(
        gm_search
            .coverage
            .iter()
            .all(|c| c.flags_revision.is_some())
    );

    let gm_att = index
        .attachment_page(&crate::attachment_index::Query {
            targets: vec![target("g", 1, "INBOX"), target("g", 1, "[Gmail]/All Mail")],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        gm_att.items.len(),
        1,
        "Gmail duplicate attachments across INBOX and All Mail must deduplicate to 1"
    );
    assert_eq!(gm_att.items[0].reference.source.folder, "INBOX");

    // Standard IMAP (gm_msgid = None) with identical RFC Message-ID in two folders keeps BOTH
    let mut std_inbox = seeded("std", 1, "INBOX", 1, 5000, "quarterly invoice");
    std_inbox.message_id = "same@std.test".into();
    let mut std_archive = seeded("std", 1, "Archive", 2, 5000, "quarterly invoice");
    std_archive.message_id = "same@std.test".into();
    insert(&index, &std_inbox);
    insert(&index, &std_archive);
    let std_search = index
        .search_page(&SearchRequest {
            query: "quarterly".into(),
            targets: vec![target("std", 1, "INBOX"), target("std", 1, "Archive")],
            page_size: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(std_search.items.len(), 2);
}

#[tokio::test]
async fn sync_folder_delta_fetches_todays_new_arrivals_and_condstore_flag_label_changes() {
    let server = crate::test_imap::state(
        "X-GM-EXT-1 CONDSTORE LIST-STATUS UIDPLUS MOVE",
        &[("INBOX", 7), ("[Gmail]/All Mail", 9)],
    );
    {
        let mut st = server.lock().unwrap();
        st.add_gmail(
            "INBOX",
            "From: a@x\r\nSubject: yesterday\r\nX-Internal-Date: 30-Nov-2026 18:00:00 +0800\r\n\r\nbody",
            &[],
            50001,
            60001,
            &["\\Inbox"],
        );
        st.add_gmail(
            "[Gmail]/All Mail",
            "From: a@x\r\nSubject: yesterday\r\nX-Internal-Date: 30-Nov-2026 18:00:00 +0800\r\n\r\nbody",
            &[],
            50001,
            60001,
            &["\\Inbox"],
        );
    }

    let index = SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("g", 1);
    index_headers_resilient(
        || async { Ok(crate::test_imap::session(server.clone()).await) },
        &index,
        &storage,
        "INBOX",
    )
    .await
    .unwrap();
    index_headers_resilient(
        || async { Ok(crate::test_imap::session(server.clone()).await) },
        &index,
        &storage,
        "[Gmail]/All Mail",
    )
    .await
    .unwrap();
    assert!(
        index
            .meta_age(&storage, "[Gmail]/All Mail")
            .unwrap()
            .is_some()
    );

    // Simulate today's arrival + remote read/label mutation on yesterday's mail
    {
        let mut s = crate::test_imap::session(server.clone()).await;
        crate::imap::select_mailbox_info(&mut s, "[Gmail]/All Mail")
            .await
            .unwrap();
        crate::download_protocol::checked_command(&mut s, "UID STORE 1 +FLAGS.SILENT (\\Seen)")
            .await
            .unwrap();
        crate::download_protocol::checked_command(
            &mut s,
            "UID STORE 1 +X-GM-LABELS.SILENT (\"\\\\Important\")",
        )
        .await
        .unwrap();
    }
    server.lock().unwrap().add_gmail(
        "[Gmail]/All Mail",
        "From: b@x\r\nSubject: today 17:38\r\nX-Internal-Date:  1-Dec-2026 17:38:00 +0800\r\n\r\nbody",
        &[],
        50002,
        60002,
        &["\\Inbox", "\\Important"],
    );

    let mut s = crate::test_imap::session(server.clone()).await;
    let caps = crate::imap::server_caps(&mut s).await.unwrap();
    let delta = sync_folder_delta(&mut s, &index, &storage, "[Gmail]/All Mail", caps)
        .await
        .unwrap();
    assert!(!delta.full_rebuild_needed);
    assert_eq!(delta.added, 1);
    assert_eq!(delta.removed, 0);
    assert!(
        delta.flags_updated.iter().any(|f| f.uid == 1 && f.seen),
        "CHANGEDSINCE must capture uid 1 read + label update"
    );

    let all_items = index.listed(&storage, "[Gmail]/All Mail").unwrap().unwrap();
    assert_eq!(
        all_items
            .iter()
            .map(|m| m.subject.as_str())
            .collect::<Vec<_>>(),
        vec!["today 17:38", "yesterday"]
    );
    assert!(all_items[1].seen);
    assert!(all_items[1].gm_labels.contains(&"\\Important".to_string()));

    // Sibling in INBOX must ALSO have been propagated to seen=true!
    let inbox_items = index.listed(&storage, "INBOX").unwrap().unwrap();
    assert!(
        inbox_items[0].seen,
        "All Mail delta flag update must propagate to INBOX sibling via gm_msgid"
    );
}

#[test]
fn legacy_db_without_encoding_fixed_column_upgrades_cleanly_on_open() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    {
        let raw_db = Connection::open(&path).unwrap();
        raw_db
            .execute_batch(
                "CREATE TABLE mail_index (
                    account_id TEXT NOT NULL,
                    folder TEXT NOT NULL,
                    uid INTEGER NOT NULL,
                    uid_validity INTEGER NOT NULL DEFAULT 0,
                    date INTEGER NOT NULL DEFAULT 0,
                    summary TEXT NOT NULL,
                    haystack TEXT NOT NULL DEFAULT '',
                    has_body INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (account_id, folder, uid)
                );
                CREATE TABLE mail_index_meta (
                    account_id TEXT NOT NULL,
                    folder TEXT NOT NULL,
                    uid_validity INTEGER NOT NULL DEFAULT 0,
                    complete INTEGER NOT NULL DEFAULT 0,
                    indexed INTEGER NOT NULL DEFAULT 0,
                    total INTEGER NOT NULL DEFAULT 0,
                    body_indexed INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (account_id, folder)
                );",
            )
            .unwrap();
        let json = serde_json::to_string(&seeded("a", 1, "INBOX", 1, 100, "pre-encoding")).unwrap();
        raw_db
            .execute(
                "INSERT INTO mail_index VALUES('a','INBOX',1,7,100,?1,'pre-encoding',0)",
                [json],
            )
            .unwrap();
    }

    let index = SearchIndex::open(&path).unwrap();
    let encoding_fixed: i64 = index
        .lock()
        .query_row(
            "SELECT encoding_fixed FROM mail_index WHERE account_id='a' AND folder='INBOX' AND uid=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(encoding_fixed, 0);
    let idx_exists: bool = index
        .lock()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='mail_index_broken_encoding')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(idx_exists);
}

#[test]
fn query_plans_use_incomplete_body_v2_broken_encoding_and_starred_gm_msgid_indexes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    {
        // Seed a DB with the old v1 mail_index_incomplete_body (missing uid_validity)
        let index = SearchIndex::open(&path).unwrap();
        let conn = index.lock();
        conn.execute_batch(
            "DROP INDEX IF EXISTS mail_index_incomplete_body;
             CREATE INDEX mail_index_incomplete_body ON mail_index(account_id,folder,local_checked,date DESC,uid DESC) WHERE body_coverage != 'full';
             DELETE FROM productivity_migrations WHERE name='mail-index-incomplete-body-v2';",
        )
        .unwrap();
    }

    // Reopening must migrate mail_index_incomplete_body to v2 (with uid_validity)
    let index = SearchIndex::open(&path).unwrap();
    let conn = index.lock();

    let inc_plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT i.uid,i.uid_validity
             FROM mail_index i
             JOIN mail_index_meta m
               ON i.account_id=m.account_id AND i.folder=m.folder AND i.uid_validity=m.uid_validity
             WHERE i.account_id=?1 AND i.folder=?2 AND i.uid_validity>0 AND i.body_coverage!='full'
             ORDER BY i.local_checked ASC,i.date DESC,i.uid DESC LIMIT ?3",
        )
        .unwrap()
        .query_map(params!["a", "INBOX", 50i64], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let inc_joined = inc_plan.join("\n");
    assert!(
        inc_joined.contains("USING INDEX mail_index_incomplete_body"),
        "incomplete_references must use mail_index_incomplete_body, got:\n{inc_joined}"
    );
    assert!(
        !inc_joined.contains("TEMP B-TREE"),
        "incomplete_references must not sort with TEMP B-TREE, got:\n{inc_joined}"
    );

    let enc_plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT uid FROM mail_index
             WHERE account_id = ?1 AND folder = ?2 AND encoding_fixed = 0
               AND instr(summary, ?3) > 0
             ORDER BY uid DESC",
        )
        .unwrap()
        .query_map(params!["a", "INBOX", "\u{fffd}"], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        enc_plan
            .iter()
            .any(|l| l.contains("USING INDEX mail_index_broken_encoding")),
        "uids_with_broken_encoding must use mail_index_broken_encoding, got: {enc_plan:?}"
    );

    let star_plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT COALESCE(inbox.summary, i.summary)
             FROM mail_index i
             LEFT JOIN mail_index inbox
               ON inbox.account_id = i.account_id
              AND upper(inbox.folder) = 'INBOX'
              AND inbox.uid_validity > 0
              AND i.gm_msgid != ''
              AND inbox.gm_msgid != ''
              AND inbox.gm_msgid = i.gm_msgid
             WHERE i.account_id = ?1 AND i.folder = ?2 AND i.uid_validity = ?3 AND i.flagged = 1
             ORDER BY COALESCE(inbox.date, i.date) DESC, i.uid DESC",
        )
        .unwrap()
        .query_map(params!["g", "[Gmail]/All Mail", 9u32], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        star_plan
            .iter()
            .any(|l| l.contains("USING INDEX mail_index_gm_msgid")),
        "listed_virtual __starred LEFT JOIN must use mail_index_gm_msgid, got: {star_plan:?}"
    );
}

#[test]
fn upsert_summaries_noop_writes_zero_fts_or_wal_changes_while_real_changes_update_fts() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local.db");
    let index = SearchIndex::open(&path).unwrap();
    let storage = crate::mail_ref::namespace("a", 1);

    let mut mail = seeded("a", 1, "INBOX", 1, 1000, "quarterly report alpha");
    index.record_snapshot(&storage, "INBOX", 7).unwrap();
    index
        .upsert_summaries(&storage, "INBOX", 7, &[mail.clone()])
        .unwrap();
    let raw = b"From: s@example.test\r\nSubject: quarterly report alpha\r\nContent-Type: text/plain\r\n\r\nfullbody-unique-token-xyz\r\n";
    index
        .index_full_body(&mail.message_ref().unwrap(), raw)
        .unwrap();
    index.checkpoint_on_exit();

    let (rev_before, changes_before): (u64, u64) = {
        let conn = index.lock();
        let rev: u64 = conn
            .query_row("SELECT revision FROM mail_index_revision WHERE id=1", [], |r| r.get(0))
            .unwrap();
        (rev, conn.total_changes())
    };
    let wal_path = root.path().join("local.db-wal");
    let wal_before = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);

    // Re-upserting identical summary on has_body=1 row must be a complete no-op (0 changes, 0 WAL growth)
    index
        .upsert_summaries(&storage, "INBOX", 7, &[mail.clone()])
        .unwrap();
    let (rev_after, changes_after): (u64, u64) = {
        let conn = index.lock();
        let rev: u64 = conn
            .query_row("SELECT revision FROM mail_index_revision WHERE id=1", [], |r| r.get(0))
            .unwrap();
        (rev, conn.total_changes())
    };
    let wal_after = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert_eq!(rev_after, rev_before);
    assert_eq!(changes_after, changes_before, "no-op upsert_summaries must touch 0 rows");
    assert_eq!(wal_after, wal_before, "no-op upsert_summaries must write 0 WAL bytes");

    // A genuine subject change on a has_body=0 row MUST update haystack and FTS5
    let mut mail2 = seeded("a", 1, "INBOX", 2, 2000, "old-subject-token");
    index
        .upsert_summaries(&storage, "INBOX", 7, &[mail2.clone()])
        .unwrap();
    mail2.subject = "brand-new-fts-token".into();
    index
        .upsert_summaries(&storage, "INBOX", 7, &[mail2.clone()])
        .unwrap();
    let hits = index
        .search_page(&SearchRequest {
            query: "brand-new-fts-token".into(),
            targets: vec![target("a", 1, "INBOX")],
            page_size: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].uid, 2);

    let old_hits = index
        .search_page(&SearchRequest {
            query: "old-subject-token".into(),
            targets: vec![target("a", 1, "INBOX")],
            page_size: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(old_hits.items.is_empty());

    // Verify FTS5 index integrity
    index
        .lock()
        .execute("INSERT INTO mail_index_fts(mail_index_fts) VALUES('integrity-check')", [])
        .unwrap();

    // Also verify mutating summary on has_body=1 row keeps full-body haystack & does not corrupt FTS5
    mail.seen = true;
    index
        .upsert_summaries(&storage, "INBOX", 7, &[mail])
        .unwrap();
    let body_hits = index
        .search_page(&SearchRequest {
            query: "fullbody-unique-token-xyz".into(),
            targets: vec![target("a", 1, "INBOX")],
            page_size: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(body_hits.items.len(), 1);
    assert!(body_hits.items[0].seen);
    index
        .lock()
        .execute("INSERT INTO mail_index_fts(mail_index_fts) VALUES('integrity-check')", [])
        .unwrap();
}
