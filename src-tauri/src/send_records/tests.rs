use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn input(id: &str) -> NewRecord {
    NewRecord {
        id: id.into(),
        account_id: "a".into(),
        from: "me@example.com".into(),
        subject: "报告".into(),
        recipients: vec!["you@example.com".into()],
        message_id: "<original@example.com>".into(),
        endpoint: "imap.example.com:993:me@example.com".into(),
        scheduled_id: None,
        previous_id: None,
    }
}
const RAW: &[u8] = b"From: me@example.com\r\nTo: you@example.com\r\nMessage-ID: <original@example.com>\r\nSubject: report\r\n\r\nbody\r\n";

#[test]
fn sidebar_send_record_count_is_account_scoped_without_page_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    for n in 0..251 {
        store.conn.lock().unwrap().execute("INSERT INTO send_records(id,account_id,created_at,previous_id,record) VALUES(?1,'a',0,NULL,'{}')",[format!("r{n}")]).unwrap();
    }
    assert_eq!(store.count("a").unwrap(), 251);
    assert_eq!(store.count("b").unwrap(), 0);
}

#[test]
fn orphaned_spool_cannot_be_overwritten_or_create_a_mismatched_record() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.persist_file("orphan", "eml", RAW).unwrap();
    assert!(
        store
            .prepare(input("orphan"), b"different content")
            .is_err()
    );
    assert_eq!(std::fs::read(store.dir.join("orphan.eml")).unwrap(), RAW);
    assert!(store.get("orphan").unwrap().is_none());
    store.prepare(input("orphan"), RAW).unwrap();
    assert_eq!(store.raw("orphan").unwrap(), RAW);
    #[cfg(windows)]
    {
        crate::private_fs::assert_private_acl(&store.dir);
        crate::private_fs::assert_private_acl(&store.dir.join("orphan.eml"));
    }
}

#[tokio::test]
async fn accepted_timestamp_is_persistent_and_copy_updates_cannot_change_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("accepted-clock"), RAW).unwrap();
    let record = execute(&store, "accepted-clock", |_| async { Ok(()) })
        .await
        .unwrap();
    let accepted = serde_json::to_value(&record).unwrap()["acceptedAt"].as_i64();
    assert!(
        accepted.is_some_and(|at| at > 0),
        "SMTP acceptance needs its own immutable persisted timestamp"
    );
    store
        .copy_result(&record.id, Err("offline".into()))
        .unwrap();
    drop(store);
    let reopened = Store::open(dir.path()).unwrap();
    assert_eq!(
        serde_json::to_value(reopened.get(&record.id).unwrap().unwrap()).unwrap()["acceptedAt"]
            .as_i64(),
        accepted
    );
}

#[test]
fn persistent_raw_and_record_do_not_change_shared_schema_version() {
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
    db.pragma_update(None, "user_version", 3).unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.get("s1").unwrap().unwrap().status, Status::Prepared);
    assert_eq!(store.raw("s1").unwrap(), RAW);
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn identity_cannot_be_reused_with_different_content_and_raw_is_verified() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    assert!(store.prepare(input("s1"), b"different").is_err());
    std::fs::write(dir.path().join("send-records/s1.eml"), b"damaged").unwrap();
    assert!(store.raw("s1").is_err());
    assert!(store.prepare(input("../escape"), RAW).is_err());
}

#[tokio::test]
async fn acceptance_is_persistent_and_repeat_submission_never_calls_transport() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    let calls = AtomicUsize::new(0);
    for _ in 0..2 {
        let result = execute(&store, "s1", |_| async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(result.status, Status::Accepted);
    }
    store
        .copy_result("s1", Err("没有已发送文件夹".into()))
        .unwrap();
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    let record = store.get("s1").unwrap().unwrap();
    assert_eq!(record.status, Status::Accepted);
    assert_eq!(record.copy_status, CopyStatus::Failed);
    assert_eq!(store.pending_copies().unwrap().len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(store.raw("s1").unwrap(), RAW);
}

#[tokio::test]
async fn interrupted_and_ambiguous_submissions_are_never_automatically_resent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("interrupted"), RAW).unwrap();
    assert!(store.begin("interrupted").unwrap());
    store.prepare(input("lost-reply"), RAW).unwrap();
    let record = execute(&store, "lost-reply", |_| async {
        Err(SendError::Unknown("连接中断".into()))
    })
    .await
    .unwrap();
    assert_eq!(record.status, Status::Unknown);
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    for id in ["interrupted", "lost-reply"] {
        let record = execute(&store, id, |_| async { panic!("unknown must not send") })
            .await
            .unwrap();
        assert_eq!(record.status, Status::Unknown);
    }
    assert!(store.pending_copies().unwrap().is_empty());
}

#[tokio::test]
async fn damaged_raw_and_write_failure_prevent_any_transport_call() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    std::fs::remove_file(dir.path().join("send-records/s1.eml")).unwrap();
    assert!(
        execute(&store, "s1", |_| async {
            panic!("missing raw must not send")
        })
        .await
        .is_err()
    );
    let blocked = dir.path().join("blocked");
    std::fs::write(&blocked, b"not a directory").unwrap();
    assert!(Store::open(&blocked).is_err());
}

#[tokio::test]
async fn accepted_but_bookkeeping_failure_stays_unknown_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("local.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_accept BEFORE UPDATE ON send_records WHEN json_extract(NEW.record, '$.status')='accepted' BEGIN SELECT RAISE(ABORT,'disk failed'); END;").unwrap();
    assert!(execute(&store, "s1", |_| async { Ok(()) }).await.is_err());
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.get("s1").unwrap().unwrap().status, Status::Unknown);
    assert_eq!(store.raw("s1").unwrap(), RAW);
}

#[test]
fn sent_copy_is_never_written_for_unconfirmed_smtp_submission() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    assert!(store.copy_result("s1", Ok(())).is_err());
}

#[test]
fn explicit_resend_has_a_new_message_id_and_preserves_binary_body() {
    let raw = b"Message-ID: <old@x>\r\n\told-fold\r\nSubject: test\r\n\r\n\xff\x00\xfe";
    let rewritten = crate::smtp::with_message_id(raw, "<new@x>");
    assert!(rewritten.starts_with(b"Message-ID: <new@x>\r\nSubject: test\r\n"));
    assert!(rewritten.ends_with(b"\r\n\r\n\xff\x00\xfe"));
}

#[tokio::test]
async fn explicit_new_attempt_prevents_a_prepared_original_from_later_sending() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("original"), RAW).unwrap();
    let mut next = input("new-attempt");
    next.previous_id = Some("original".into());
    store.prepare(next, RAW).unwrap();
    let result = execute(&store, "original", |_| async {
        panic!("superseded draft must not send")
    })
    .await
    .unwrap();
    assert_eq!(result.status, Status::Rejected);
}

#[tokio::test]
async fn concurrent_submissions_call_transport_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.prepare(input("s1"), RAW).unwrap();
    let calls = AtomicUsize::new(0);
    let (first, second) = tokio::join!(
        execute(&store, "s1", |_| async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(())
        }),
        execute(&store, "s1", |_| async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    );
    assert_eq!(first.unwrap().status, Status::Accepted);
    assert!(matches!(
        second.unwrap().status,
        Status::Submitting | Status::Accepted
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn legacy_interrupted_schedule_remains_unknown_even_when_rescheduled() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let outbox = crate::outbox::Outbox::new(dir.path().join("outbox"));
    let item = outbox
        .add(
            crate::outbox::Item {
                account_id: "a".into(),
                sending: true,
                message_id: "<original@example.com>".into(),
                recipients: vec!["you@example.com".into()],
                ..Default::default()
            },
            RAW,
            RAW,
        )
        .unwrap();
    let account: crate::config::Account = serde_json::from_value(serde_json::json!({"id":"a","kind":"custom","email":"me@example.com","name":"Me","imapHost":"imap.example.com","imapPort":993,"smtpHost":"smtp.example.com","smtpPort":465})).unwrap();
    // 导入未知记录必须在 INSERT 时就是 unknown，不能先 prepared 再 UPDATE。
    store.conn.lock().unwrap().execute_batch("CREATE TRIGGER stop_updates BEFORE UPDATE ON send_records BEGIN SELECT RAISE(FAIL, 'interrupted before update'); END;").unwrap();
    crate::sending::recover_outbox(&store, &outbox, &[account]).unwrap();
    outbox
        .modify("a", item.id, |i| {
            i.attempts = 0;
            i.send_at = 0;
        })
        .unwrap();
    let records = store.list(None).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status, Status::Unknown);
    assert!(!store.begin(&records[0].id).unwrap());
}

#[test]
fn changing_schedule_cannot_erase_an_uncertain_submission_even_if_import_failed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let outbox = crate::outbox::Outbox::new(dir.path().join("outbox"));
    let item = outbox
        .add(
            crate::outbox::Item {
                account_id: "a".into(),
                recipients: vec!["you@example.com".into()],
                ..Default::default()
            },
            RAW,
            RAW,
        )
        .unwrap();
    assert!(crate::sending::ensure_reschedulable(&store, &item).is_ok());
    let sending = outbox.modify("a", item.id, |i| i.sending = true).unwrap();
    assert!(crate::sending::ensure_reschedulable(&store, &sending).is_err());
    std::fs::remove_file(dir.path().join(format!("outbox/a/{}.eml", item.id))).unwrap();
    outbox.recover_interrupted().unwrap();
    let interrupted = outbox.get("a", item.id).unwrap();
    assert!(crate::sending::ensure_reschedulable(&store, &interrupted).is_err());
}

#[test]
fn copy_backoff_not_applicable_deferred_drafts_and_unknown_reconciliation_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();

    // 1) CopyStatus 指数退避（15s -> 1m -> 5m -> 15m -> 60m）与 NotApplicable 终态停止轮询
    store.prepare(input("imap-copy"), RAW).unwrap();
    assert!(store.begin("imap-copy").unwrap());
    store.finish_submission("imap-copy", Ok(()), 1_000).unwrap();
    assert_eq!(store.due_copies(1_000).unwrap().len(), 1);

    let expected_ms = [15_000i64, 60_000, 300_000, 900_000, 3_600_000, 3_600_000];
    let mut now_at = 1_000i64;
    for wait in expected_ms {
        let failed = store
            .copy_result_at("imap-copy", Err("IMAP append timeout".into()), now_at)
            .unwrap();
        assert_eq!(failed.copy_status, CopyStatus::Failed);
        assert_eq!(failed.next_copy_at, now_at + wait);
        assert!(store.due_copies(now_at + wait - 1).unwrap().is_empty());
        assert_eq!(
            store.next_copy_wake_duration(now_at).unwrap(),
            Some(Duration::from_millis(wait as u64))
        );
        assert_eq!(store.due_copies(now_at + wait).unwrap().len(), 1);
        now_at += wait;
    }

    // POP3 / 已换端点标记为 NotApplicable 后永久移出 pending_copies 与 due_copies
    let na = store.copy_not_applicable("imap-copy", None).unwrap();
    assert_eq!(na.copy_status, CopyStatus::NotApplicable);
    assert!(store.pending_copies().unwrap().is_empty());
    assert!(store.due_copies(i64::MAX / 2).unwrap().is_empty());
    assert_eq!(store.next_copy_wake_duration(now_at).unwrap(), None);

    // 2) 延迟草稿清理：即使副本已保存，未完成草稿清理前仍留在恢复队列，清理后退出队列
    store.prepare(input("with-drafts"), RAW).unwrap();
    store
        .attach_draft_refs(
            "with-drafts",
            vec![crate::drafts::DraftRef {
                account_id: "a".into(),
                receive_epoch: 1,
                folder: "Drafts".into(),
                uid: Some(42),
                uid_validity: Some(7),
                message_id: "<d42@example.com>".into(),
                superseded: vec![],
            }],
        )
        .unwrap();
    assert!(store.begin("with-drafts").unwrap());
    store
        .finish_submission("with-drafts", Ok(()), 2_000)
        .unwrap();
    store.copy_result_at("with-drafts", Ok(()), 2_000).unwrap();
    assert_eq!(
        store.due_copies(2_000).unwrap().len(),
        1,
        "关联草稿尚未清理时继续由后台工作者处理"
    );
    store.mark_drafts_cleaned("with-drafts").unwrap();
    assert!(store.pending_copies().unwrap().is_empty());

    // 3) Unknown 记录在 IMAP Sent 按 Message-ID 核对命中后原子晋升为 Accepted + Saved
    store.prepare(input("ambiguous"), RAW).unwrap();
    assert!(store.begin("ambiguous").unwrap());
    store
        .finish_submission(
            "ambiguous",
            Err(SendError::Unknown("等待 SMTP 响应超时".into())),
            3_000,
        )
        .unwrap();
    let confirmed = store
        .confirm_unknown_as_accepted("ambiguous", 5_000)
        .unwrap();
    assert_eq!(confirmed.status, Status::Accepted);
    assert_eq!(confirmed.copy_status, CopyStatus::Saved);
    assert_eq!(confirmed.accepted_at, Some(5_000));
    assert!(confirmed.error.is_none());
}

#[test]
fn scheduled_manual_resend_stops_auto_retry_even_after_restart() {
    for accepted in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let outbox = crate::outbox::Outbox::new(dir.path().join("outbox"));
        let item = outbox
            .add(
                crate::outbox::Item {
                    account_id: "a".into(),
                    send_at: 1000,
                    ..Default::default()
                },
                RAW,
                RAW,
            )
            .unwrap();
        let mut first = input("scheduled-t1");
        first.scheduled_id = Some(item.id);
        store.prepare(first, RAW).unwrap();
        assert!(store.begin("scheduled-t1").unwrap());
        store
            .finish_submission(
                "scheduled-t1",
                Err(SendError::Transient("offline".into())),
                1100,
            )
            .unwrap();
        outbox
            .modify("a", item.id, |i| {
                i.failed_transient_with_wake_grace("offline", 1100)
            })
            .unwrap();
        store
            .prepare_resend("scheduled-t1", input("manual"), RAW, "smtp-a", 1)
            .unwrap();
        assert!(store.begin("manual").unwrap());
        if accepted {
            store.finish_submission("manual", Ok(()), 1200).unwrap();
        }
        // Crash during SMTP or after acceptance, before removing the scheduled file.
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert!(crate::sending::ensure_reschedulable(&store, &item).is_err());
        crate::sending::recover_outbox(&store, &outbox, &[]).unwrap();
        assert!(outbox.due(9000).unwrap().is_empty());
        assert_eq!(outbox.list(None).unwrap().is_empty(), accepted);
    }
}

#[test]
fn scheduled_legacy_manual_retry_chain_stays_linked_and_scoped_to_its_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    for (id, previous, schedule) in [
        ("first", None, Some(6)),
        ("legacy", Some("first"), None),
        ("legacy2", Some("legacy"), None),
    ] {
        let mut attempt = input(id);
        attempt.previous_id = previous.map(String::from);
        attempt.scheduled_id = schedule;
        store.prepare(attempt, RAW).unwrap();
        assert!(store.begin(id).unwrap());
        store
            .finish_submission(id, Err(SendError::Unknown("interrupted".into())), 1000)
            .unwrap();
    }
    let mut unrelated = input("other");
    unrelated.account_id = "b".into();
    unrelated.scheduled_id = Some(6);
    store.prepare(unrelated, RAW).unwrap();
    assert!(store.begin("other").unwrap());
    store.finish_submission("other", Ok(()), 1000).unwrap();
    assert_eq!(
        store.scheduled_records("a", 6, "legacy-key").unwrap().len(),
        3
    );
    let retry = store
        .prepare_resend("legacy2", input("new"), RAW, "smtp-a", 1)
        .unwrap();
    assert_eq!(retry.scheduled_id, Some(6));
    assert_eq!(
        store.scheduled_records("a", 6, "legacy-key").unwrap().len(),
        4
    );
}

#[test]
fn scheduled_stale_attempt_cannot_resend_after_another_attempt_was_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    for (id, outcome) in [
        ("first", Err(SendError::Transient("offline".into()))),
        ("second", Ok(())),
    ] {
        let mut attempt = input(id);
        attempt.scheduled_id = Some(42);
        store.prepare(attempt, RAW).unwrap();
        assert!(store.begin(id).unwrap());
        store.finish_submission(id, outcome, 1000).unwrap();
    }
    assert!(
        store
            .prepare_resend("first", input("manual"), RAW, "smtp-a", 1)
            .is_err()
    );
    assert!(store.get("manual").unwrap().is_none());
}

#[test]
fn scheduled_per_attempt_transient_failures_allow_reschedule_and_retry_until_accepted_or_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let outbox = crate::outbox::Outbox::new(dir.path().join("outbox"));
    let item = outbox
        .add(
            crate::outbox::Item {
                account_id: "a".into(),
                send_at: 1_000,
                recipients: vec!["you@example.com".into()],
                message_id: "<sched@example.com>".into(),
                ..Default::default()
            },
            RAW,
            RAW,
        )
        .unwrap();
    let account: crate::config::Account = serde_json::from_value(serde_json::json!({
        "id":"a","kind":"custom","email":"me@example.com","name":"Me",
        "imapHost":"imap.example.com","imapPort":993,"smtpHost":"smtp.example.com","smtpPort":465
    }))
    .unwrap();

    // 第一次尝试因瞬态断网失败（记录为 -t1 Rejected），既不锁死改时间，重启 recover_outbox 也不抹杀重试
    let mut t1 = input("scheduled-attempt-t1");
    t1.scheduled_id = Some(item.id);
    store.prepare(t1, RAW).unwrap();
    assert!(store.begin("scheduled-attempt-t1").unwrap());
    store
        .finish_submission(
            "scheduled-attempt-t1",
            Err(SendError::Transient("network unreachable".into())),
            1_100,
        )
        .unwrap();
    outbox
        .modify("a", item.id, |i| {
            i.failed_transient_with_wake_grace("network unreachable", 1_100)
        })
        .unwrap();

    let after_t1 = outbox.get("a", item.id).unwrap();
    assert!(
        crate::sending::ensure_reschedulable(&store, &after_t1).is_ok(),
        "明确未投递的瞬态失败允许用户修改发送时间"
    );
    crate::sending::recover_outbox(&store, &outbox, &[account.clone()]).unwrap();
    assert!(
        outbox.get("a", item.id).unwrap().attempts < crate::outbox::MAX_ATTEMPTS,
        "重启恢复不得把待退避重试的定时邮件永久熔断"
    );

    // 第二次尝试（如立即发送或退避到期 -t2）一旦进入 Unknown，则立即锁死改时间
    let mut t2 = input("scheduled-attempt-t2");
    t2.scheduled_id = Some(item.id);
    store.prepare(t2, RAW).unwrap();
    assert!(store.begin("scheduled-attempt-t2").unwrap());
    store
        .finish_submission(
            "scheduled-attempt-t2",
            Err(SendError::Unknown("DATA connection reset".into())),
            6_200,
        )
        .unwrap();
    let after_t2 = outbox.get("a", item.id).unwrap();
    assert!(
        crate::sending::ensure_reschedulable(&store, &after_t2).is_err(),
        "存在 Unknown 尝试时必须禁止改时间重发"
    );
}
