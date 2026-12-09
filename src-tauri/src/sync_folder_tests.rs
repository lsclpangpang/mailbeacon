use super::*;
use crate::{rules, test_imap};

fn raw(subject: &str, days_ago: i64) -> String {
    format!(
        "From: sender@example.invalid\r\nSubject: {subject}\r\nX-Internal-Date: {}\r\n\r\nbody\r\n",
        (chrono::Utc::now() - chrono::Duration::days(days_ago)).format("%d-%b-%Y %H:%M:%S +0000")
    )
}

fn cursor() -> Cursor {
    Cursor {
        uid_validity: 3,
        ..Default::default()
    }
}

fn move_to(folder: &str) -> rules::Actions {
    rules::Actions {
        move_to: Some(folder.into()),
        ..Default::default()
    }
}

#[test]
fn changed_folder_events_carry_paths_without_reusing_the_source_message_uid() {
    let event = serde_json::to_value(Event::FolderChanged {
        account_id: "a",
        folder: "special",
    })
    .unwrap();
    assert_eq!(
        event,
        serde_json::json!({"type": "folderChanged", "accountId": "a", "folder": "special"})
    );
}

#[tokio::test]
async fn rule_moves_refresh_only_confirmed_targets_without_notification_opt_in() {
    let server = test_imap::state("MOVE UIDPLUS", &[("INBOX", 3), ("special", 7), ("Work", 9)]);
    let (first, rejected, third) = {
        let mut state = server.lock().unwrap();
        state.mailbox("special").next_uid = 700;
        (
            state.add("INBOX", &raw("first", 0), &[]),
            state.add("INBOX", &raw("rejected", 0), &[]),
            state.add("INBOX", &raw("third", 0), &[]),
        )
    };
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let batches = vec![
        (move_to("special"), vec![first]),
        (move_to("Missing"), vec![rejected]),
        (move_to("special"), vec![third]),
    ];
    let prefs = crate::prefs::Prefs::default();
    assert!(prefs.extra_folders("a").is_empty());
    let mut pending = PendingFolderChanges::default();
    let done = rules::execute_with_progress(&mut session, &batches, |actions, applied| {
        pending.record(actions, applied, 3);
    })
    .await
    .unwrap();
    assert_eq!(done.moved, vec![first, third]);
    assert_eq!(done.errors.len(), 1);
    let mut removals = Vec::new();
    let mut changed = Vec::new();
    pending
        .retry(
            |validity, uids| {
                removals.push((validity, uids.to_vec()));
                Ok(true)
            },
            |folder| {
                changed.push(folder.to_owned());
                Ok(true)
            },
        )
        .unwrap();
    assert_eq!(changed, vec!["special"]);
    let mut removed = removals[0].1.clone();
    removed.sort_unstable();
    assert_eq!(removals[0].0, 3);
    assert_eq!(removed, vec![first, third]);
    let state = server.lock().unwrap();
    let target = &state.mailboxes[1].messages;
    assert_eq!(
        target.iter().map(|mail| mail.uid).collect::<Vec<_>>(),
        vec![700, 701]
    );
    assert!(
        target
            .iter()
            .all(|mail| mail.uid != first && mail.uid != third),
        "target rows must be fetched with their actual destination UID"
    );
    assert_eq!(state.mailboxes[0].messages[0].uid, rejected);
}

#[tokio::test]
async fn confirmed_rule_moves_survive_later_disconnects_and_local_refresh_retries() {
    let server = test_imap::state("MOVE UIDPLUS", &[("INBOX", 3), ("special", 7), ("Work", 9)]);
    let (first, second) = {
        let mut state = server.lock().unwrap();
        (
            state.add("INBOX", &raw("first", 0), &[]),
            state.add("INBOX", &raw("second", 0), &[]),
        )
    };
    server.lock().unwrap().disconnect = vec![format!("UID MOVE {second} ")];
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let mut pending = PendingFolderChanges::default();
    let result = rules::execute_with_progress(
        &mut session,
        &[
            (move_to("special"), vec![first]),
            (move_to("Work"), vec![second]),
        ],
        |actions, applied| pending.record(actions, applied, 3),
    )
    .await;
    assert!(
        result.is_err(),
        "a disconnected batch must still trigger reconnection"
    );
    let mut removed = Vec::new();
    assert!(
        pending
            .retry(
                |_, uids| {
                    removed.extend_from_slice(uids);
                    Ok(true)
                },
                |_| anyhow::bail!("temporary local index write failure"),
            )
            .is_err()
    );
    assert_eq!(removed, vec![first]);
    let mut changed = Vec::new();
    pending
        .retry(
            |_, _| panic!("a successful source deletion must not run again"),
            |folder| {
                changed.push(folder.to_owned());
                Ok(true)
            },
        )
        .unwrap();
    assert_eq!(changed, vec!["special"]);
    pending
        .retry(
            |_, _| panic!("successful updates must leave no pending source"),
            |_| panic!("successful updates must leave no pending target"),
        )
        .unwrap();
    let commands = &server.lock().unwrap().commands;
    assert_eq!(
        commands
            .iter()
            .filter(|command| command.starts_with(&format!("UID MOVE {first} ")))
            .count(),
        1,
        "retrying local changes must not repeat a confirmed MOVE"
    );
}

#[tokio::test]
async fn watched_baselines_old_mail_and_rebuilt_folders_refresh_without_old_notifications() {
    let server = test_imap::state("IDLE", &[("INBOX", 3), ("special", 7)]);
    server
        .lock()
        .unwrap()
        .add("special", &raw("existing", 300), &[]);
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let mut cursor = cursor();
    let folders = vec!["special".into()];
    let mut changed = Vec::new();
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
        changed.push(folder.to_owned());
        Ok(())
    })
    .await
    .unwrap();
    assert!(
        news.is_empty(),
        "initial baseline must not announce existing mail"
    );
    assert_eq!(
        changed,
        vec!["special"],
        "baseline must invalidate a potentially old local list"
    );
    changed.clear();
    extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
        changed.push(folder.to_owned());
        Ok(())
    })
    .await
    .unwrap();
    assert!(
        changed.is_empty(),
        "an unchanged folder must not rebuild every 30 seconds"
    );

    server
        .lock()
        .unwrap()
        .add("special", &raw("moved old mail", 300), &[]);
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
        changed.push(folder.to_owned());
        Ok(())
    })
    .await
    .unwrap();
    assert!(
        news.is_empty(),
        "old mail still must not produce a notification"
    );
    assert_eq!(
        changed,
        vec!["special"],
        "notification filtering must not suppress list updates"
    );
    changed.clear();
    server.lock().unwrap().mailbox("special").validity = 8;
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
        changed.push(folder.to_owned());
        Ok(())
    })
    .await
    .unwrap();
    assert!(news.is_empty());
    assert_eq!(changed, vec!["special"]);
}

#[tokio::test]
async fn a_gmail_duplicate_still_refreshes_its_destination_list() {
    let server = test_imap::state("IDLE", &[("INBOX", 3), ("Label", 7)]);
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let mut cursor = cursor();
    let folders = vec!["Label".into()];
    extra_folder_updates(&mut session, "a", &folders, &mut cursor, |_| Ok(()))
        .await
        .unwrap();
    let mail = raw("same mail", 0);
    let inbox_uid = server.lock().unwrap().add("INBOX", &mail, &[]);
    let seen = imap::fetch_summaries(&mut session, &inbox_uid.to_string(), "a", INBOX)
        .await
        .unwrap();
    cursor.remember_inbox(&seen);
    server.lock().unwrap().add("Label", &mail, &[]);
    let mut changed = Vec::new();
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
        changed.push(folder.to_owned());
        Ok(())
    })
    .await
    .unwrap();
    assert!(news.is_empty(), "the same mail must not notify twice");
    assert_eq!(changed, vec!["Label"]);
}

#[tokio::test]
async fn local_folder_update_failures_do_not_disconnect_a_healthy_mail_check() {
    let server = test_imap::state("IDLE", &[("INBOX", 3), ("special", 7), ("Work", 9)]);
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let mut cursor = cursor();
    let folders = vec!["special".into(), "Work".into()];
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |_| {
        anyhow::bail!("local index busy")
    })
    .await
    .expect("a local SQLite failure must not mark the IMAP connection offline");
    assert!(news.is_empty(), "a baseline must not announce old mail");
    assert_eq!(cursor.folders.0["special"].next, 1);
    assert_eq!(cursor.folders.0["Work"].next, 1);
    {
        let mut state = server.lock().unwrap();
        state.add("special", &raw("first", 0), &[]);
        state.add("Work", &raw("second", 0), &[]);
    }
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
        anyhow::ensure!(folder != "Work", "local index busy");
        Ok(())
    })
    .await
    .expect("new-mail detection must continue while the local cache is busy");
    assert_eq!(
        news.iter()
            .map(|(folder, _)| folder.as_str())
            .collect::<Vec<_>>(),
        vec!["special", "Work"],
        "local writes must not swallow either folder's notifications"
    );
    assert_eq!(cursor.folders.0["special"].next, 2);
    assert_eq!(cursor.folders.0["Work"].next, 2);
    let mut retried = Vec::new();
    cursor
        .folder_changes
        .retry(
            |_, _| panic!("retrying a watched folder must never execute a MOVE"),
            |folder| {
                retried.push(folder.to_owned());
                Ok(true)
            },
        )
        .unwrap();
    retried.sort();
    assert_eq!(retried, vec!["Work", "special"]);
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |_| {
        panic!("an unchanged folder should not restart local updates")
    })
    .await
    .unwrap();
    assert!(news.is_empty());
}

#[tokio::test]
async fn pending_local_updates_survive_a_later_real_imap_disconnect() {
    let server = test_imap::state("IDLE", &[("INBOX", 3), ("special", 7), ("Work", 9)]);
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let mut cursor = cursor();
    let folders = vec!["special".into(), "Work".into()];
    extra_folder_updates(&mut session, "a", &folders, &mut cursor, |_| Ok(()))
        .await
        .unwrap();
    {
        let mut state = server.lock().unwrap();
        state.add("special", &raw("first", 0), &[]);
        state.add("Work", &raw("second", 0), &[]);
        state.disconnect = vec!["EXAMINE \"Work\"".into()];
    }
    assert!(
        extra_folder_updates(&mut session, "a", &folders, &mut cursor, |folder| {
            anyhow::ensure!(folder != "special", "local index busy");
            Ok(())
        })
        .await
        .is_err(),
        "an actual IMAP disconnect must still trigger reconnection"
    );
    assert!(
        server
            .lock()
            .unwrap()
            .commands
            .iter()
            .any(|command| command == "EXAMINE \"Work\""),
        "the earlier local failure must not abort the server check"
    );
    assert_eq!(
        cursor.folders.0["special"].next, 1,
        "a real connection failure must keep unannounced notifications retryable"
    );
    let mut retried = Vec::new();
    cursor
        .folder_changes
        .retry(
            |_, _| panic!("watched-folder recovery has no source MOVE"),
            |folder| {
                retried.push(folder.to_owned());
                Ok(true)
            },
        )
        .unwrap();
    assert_eq!(
        retried,
        vec!["special"],
        "local work must survive the later network error"
    );
    server.lock().unwrap().disconnect.clear();
    let mut session = test_imap::session(server.clone()).await;
    session.select(INBOX).await.unwrap();
    let (news, _) = extra_folder_updates(&mut session, "a", &folders, &mut cursor, |_| Ok(()))
        .await
        .unwrap();
    assert_eq!(
        news.iter()
            .map(|(folder, _)| folder.as_str())
            .collect::<Vec<_>>(),
        vec!["special", "Work"]
    );
}

#[tokio::test]
async fn rapid_cached_auto_reads_coalesce_without_flags_revision_suicide() {
    let server = test_imap::state("IMAP4rev1 MOVE UIDPLUS", &[("INBOX", 7)]);
    {
        let mut s = server.lock().unwrap();
        for i in 1..=5 {
            s.add("INBOX", &raw(&format!("mail-{i}"), 0), &[]);
        }
    }
    let index = crate::search_index::SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("a", 1);
    crate::search_index::index_headers_resilient(
        || {
            let server = server.clone();
            async move { Ok(test_imap::session(server).await) }
        },
        &index,
        &storage,
        "INBOX",
    )
    .await
    .unwrap();

    // Simulate rapid clicking of all 5 unread cached emails before background IMAP flush runs.
    for uid in 1..=5 {
        let src = crate::mail_ref::MessageRef {
            account_id: "a".into(),
            receive_epoch: 1,
            folder: "INBOX".into(),
            uid_validity: 7,
            uid,
        };
        let (rev, updates) = index.mark_auto_read_local(&src).unwrap();
        assert_eq!(rev, u64::from(uid));
        assert_eq!(updates.len(), 1);
        assert!(updates[0].seen);
    }

    // Even if a passive server flags snapshot arrives BEFORE the pending queue flushes to IMAP,
    // pending local auto-reads must NOT revert to unread!
    let stale_server_flags: Vec<imap::FlagState> = (1..=5)
        .map(|uid| imap::FlagState {
            uid,
            seen: false,
            flagged: false,
            gm_msgid: None,
            gm_labels: None,
        })
        .collect();
    let (current, _) = index
        .update_flag_states_if_current(&storage, "INBOX", 7, 5, &stale_server_flags)
        .unwrap();
    assert!(current);
    let (listed, rev) = index
        .list_request_snapshot_with_revision(&storage, "INBOX", None, false)
        .unwrap()
        .unwrap();
    assert_eq!(rev, 5);
    assert!(
        listed.iter().all(|m| m.seen),
        "pending auto-read flags must shield all 5 messages against stale server seen=false"
    );

    // Flush due pending flags in ONE coalesced IMAP UID STORE batch (no flags_revision suicide!).
    let now_ms = chrono::Utc::now().timestamp_millis();
    let due = index.due_pending_flags("a", 1, now_ms).unwrap();
    assert_eq!(due.len(), 5);
    let mut session = test_imap::session(server.clone()).await;
    server.lock().unwrap().commands.clear();
    let (completed, sel) = crate::mail_read_commands::flush_pending_group_with_session(
        &mut session,
        &index,
        "a",
        1,
        "INBOX",
        7,
        &due,
        None,
    )
    .await
    .unwrap();
    assert_eq!(completed, 5);
    assert_eq!(sel, Some(7));
    assert!(
        index
            .due_pending_flags("a", 1, now_ms + 1_000)
            .unwrap()
            .is_empty()
    );

    let mut state = server.lock().unwrap();
    let store_cmds: Vec<_> = state
        .commands
        .iter()
        .filter(|c| c.starts_with("UID STORE"))
        .collect();
    assert_eq!(
        store_cmds.len(),
        1,
        "all 5 rapid auto-reads must coalesce into a single UID STORE command: {store_cmds:?}"
    );
    assert!(
        state
            .mailbox("INBOX")
            .messages
            .iter()
            .all(|m| m.flags.iter().any(|f| f == "\\Seen")),
        "all 5 messages must be marked \\Seen on IMAP server"
    );
    drop(state);

    // Unindexed starred mail: mark_auto_read_local must NOT emit a fabricated flagged=false update,
    // and must preserve flagged=true when the summary later arrives!
    let unindexed_starred = crate::mail_ref::MessageRef {
        account_id: "a".into(),
        receive_epoch: 1,
        folder: "INBOX".into(),
        uid_validity: 7,
        uid: 99,
    };
    let (rev_unindexed, unindexed_updates) =
        index.mark_auto_read_local(&unindexed_starred).unwrap();
    assert!(rev_unindexed > 5);
    assert!(
        unindexed_updates.is_empty(),
        "unindexed auto-read must never fabricate PropagatedFlagUpdate with flagged=false"
    );
}

#[tokio::test]
async fn explicit_mark_unread_supersedes_pending_auto_read_without_clobber() {
    let server = test_imap::state("IMAP4rev1 MOVE UIDPLUS", &[("INBOX", 7)]);
    server
        .lock()
        .unwrap()
        .add("INBOX", &raw("contested", 0), &[]);
    let index = crate::search_index::SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("a", 1);
    crate::search_index::index_headers_resilient(
        || {
            let server = server.clone();
            async move { Ok(test_imap::session(server).await) }
        },
        &index,
        &storage,
        "INBOX",
    )
    .await
    .unwrap();

    let src = crate::mail_ref::MessageRef {
        account_id: "a".into(),
        receive_epoch: 1,
        folder: "INBOX".into(),
        uid_validity: 7,
        uid: 1,
    };
    let (_, _) = index.mark_auto_read_local(&src).unwrap();
    let stale_due = index
        .due_pending_flags("a", 1, chrono::Utc::now().timestamp_millis())
        .unwrap();
    assert_eq!(stale_due.len(), 1);

    // User immediately clicks "Mark Unread" on high-priority command lane before flusher runs.
    let mut session = test_imap::session(server.clone()).await;
    let (outcomes, _, _, healthy) = crate::operations::mutate_batch_indexed_detailed(
        &mut session,
        Some(&index),
        std::slice::from_ref(&src),
        1,
        "seen",
        Some(false),
        None,
        false,
        None,
        None,
        imap::ServerCaps::default(),
        &[],
    )
    .await;
    assert!(healthy);
    assert_eq!(outcomes[0].status, "succeeded");

    // Now the low-priority flusher runs with its previously read `stale_due` slice:
    // it must re-verify pending state and issue ZERO UID STORE commands!
    server.lock().unwrap().commands.clear();
    let (flushed, _) = crate::mail_read_commands::flush_pending_group_with_session(
        &mut session,
        &index,
        "a",
        1,
        "INBOX",
        7,
        &stale_due,
        Some(7),
    )
    .await
    .unwrap();
    assert_eq!(flushed, 0);
    assert!(
        server
            .lock()
            .unwrap()
            .commands
            .iter()
            .all(|c| !c.starts_with("UID STORE")),
        "superseded auto-read must never re-mark the message \\Seen on IMAP"
    );
    assert!(
        !server.lock().unwrap().mailbox("INBOX").messages[0]
            .flags
            .iter()
            .any(|f| f == "\\Seen")
    );
    assert!(!index.snapshot_summary(&src).unwrap().seen);
}

#[tokio::test]
async fn gmail_inbox_arrival_and_flag_changes_sync_all_mail_and_projected_labels_live() {
    let server = test_imap::state(
        "IMAP4rev1 IDLE MOVE UIDPLUS LIST-STATUS CONDSTORE X-GM-EXT-1",
        &[
            ("INBOX", 3),
            ("[Gmail]/All Mail", 9),
            ("[Gmail]/Important", 11),
            ("Work", 12),
            ("[Gmail]/Trash", 13),
        ],
    );
    {
        let mut s = server.lock().unwrap();
        s.set_mailbox_attrs("[Gmail]/All Mail", &["\\All"]);
        s.set_mailbox_attrs("[Gmail]/Important", &["\\Important"]);
        s.set_mailbox_attrs("[Gmail]/Trash", &["\\Trash"]);
        let yesterday = raw("yesterday-mail", 1);
        s.add_gmail(
            "INBOX",
            &yesterday,
            &[],
            9001001,
            8001001,
            &["\\Inbox", "\\Important"],
        );
        s.add_gmail(
            "[Gmail]/All Mail",
            &yesterday,
            &[],
            9001001,
            8001001,
            &["\\Inbox", "\\Important"],
        );
    }

    let index = crate::search_index::SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("a", 1);
    let mut session = test_imap::session(server.clone()).await;
    let caps = imap::server_caps(&mut session).await.unwrap();
    assert!(caps.gmail_ext && caps.condstore && caps.list_status);
    let (folders, _) = imap::list_folders_with_status_info(&mut session, Some(caps))
        .await
        .unwrap();
    index.save_folders("a", 1, &folders).unwrap();

    for folder in ["INBOX", "[Gmail]/All Mail"] {
        crate::search_index::index_headers_resilient(
            || {
                let server = server.clone();
                async move { Ok(test_imap::session(server).await) }
            },
            &index,
            &storage,
            folder,
        )
        .await
        .unwrap();
    }

    // Today's email arrives in Gmail INBOX + [Gmail]/All Mail + Important + Work!
    {
        let mut s = server.lock().unwrap();
        let today = raw("today-arrival", 0);
        s.add_gmail(
            "INBOX",
            &today,
            &[],
            9001002,
            8001002,
            &["\\Inbox", "\\Important", "Work"],
        );
        s.add_gmail(
            "[Gmail]/All Mail",
            &today,
            &[],
            9001002,
            8001002,
            &["\\Inbox", "\\Important", "Work"],
        );
    }

    // Incremental delta sync on [Gmail]/All Mail brings in today's email without rebuilding!
    let delta = crate::search_index::sync_folder_delta(
        &mut session,
        &index,
        &storage,
        "[Gmail]/All Mail",
        caps,
    )
    .await
    .unwrap();
    assert!(!delta.full_rebuild_needed);
    assert_eq!(delta.added, 1);

    let (all_items, _) = index
        .list_request_snapshot_with_revision(&storage, "[Gmail]/All Mail", None, false)
        .unwrap()
        .unwrap();
    assert_eq!(all_items.len(), 2);
    assert_eq!(all_items[0].subject, "today-arrival");
    assert_eq!(all_items[0].gm_msgid.as_deref(), Some("9001002"));

    // Projected views ([Gmail]/Important & Work) immediately include today's email with true All Mail MessageRef!
    let (imp_items, _) = index
        .list_request_snapshot_with_revision(&storage, "[Gmail]/Important", None, false)
        .unwrap()
        .unwrap();
    assert_eq!(imp_items.len(), 2);
    assert_eq!(imp_items[0].subject, "today-arrival");
    assert_eq!(imp_items[0].folder, "[Gmail]/All Mail");

    let (work_items, _) = index
        .list_request_snapshot_with_revision(&storage, "Work", None, false)
        .unwrap()
        .unwrap();
    assert_eq!(work_items.len(), 1);
    assert_eq!(work_items[0].subject, "today-arrival");
    assert_eq!(work_items[0].folder, "[Gmail]/All Mail");

    // Also index INBOX new arrival, then mark read in INBOX -> All Mail & projected views flip seen=true immediately!
    let _ = crate::search_index::sync_folder_delta(&mut session, &index, &storage, "INBOX", caps)
        .await
        .unwrap();
    let inbox_today = crate::mail_ref::MessageRef {
        account_id: "a".into(),
        receive_epoch: 1,
        folder: "INBOX".into(),
        uid_validity: 3,
        uid: 2,
    };
    let (_, updates) = index.mark_auto_read_local(&inbox_today).unwrap();
    assert_eq!(
        updates.len(),
        2,
        "must update both INBOX and [Gmail]/All Mail siblings"
    );
    let (all_after_read, _) = index
        .list_request_snapshot_with_revision(&storage, "[Gmail]/All Mail", None, false)
        .unwrap()
        .unwrap();
    assert!(all_after_read.iter().find(|m| m.uid == 2).unwrap().seen);

    // External Gmail client stars UID 2 in [Gmail]/All Mail -> CONDSTORE CHANGEDSINCE delta propagates to INBOX!
    session.select("[Gmail]/All Mail").await.unwrap();
    crate::download_protocol::checked_command(
        &mut session,
        "UID STORE 2 +FLAGS.SILENT (\\Flagged)",
    )
    .await
    .unwrap();
    crate::download_protocol::checked_command(
        &mut session,
        "UID STORE 2 +X-GM-LABELS.SILENT (\\Starred)",
    )
    .await
    .unwrap();
    let star_delta = crate::search_index::sync_folder_delta(
        &mut session,
        &index,
        &storage,
        "[Gmail]/All Mail",
        caps,
    )
    .await
    .unwrap();
    assert_eq!(star_delta.flags_updated.len(), 1);
    assert!(index.snapshot_summary(&inbox_today).unwrap().flagged);
}

#[tokio::test]
async fn gmail_projected_row_archive_move_trash_and_undo_use_x_gm_labels_and_clean_siblings() {
    let server = test_imap::state(
        "IMAP4rev1 IDLE MOVE UIDPLUS LIST-STATUS CONDSTORE X-GM-EXT-1",
        &[
            ("INBOX", 3),
            ("[Gmail]/All Mail", 9),
            ("Work", 12),
            ("Personal", 14),
            ("[Gmail]/Trash", 13),
        ],
    );
    {
        let mut s = server.lock().unwrap();
        s.set_mailbox_attrs("[Gmail]/All Mail", &["\\All"]);
        s.set_mailbox_attrs("[Gmail]/Trash", &["\\Trash"]);
        let mail1 = raw("project-spec", 0);
        s.add_gmail("INBOX", &mail1, &[], 777001, 666001, &["\\Inbox", "Work"]);
        s.add_gmail(
            "[Gmail]/All Mail",
            &mail1,
            &[],
            777001,
            666001,
            &["\\Inbox", "Work"],
        );
    }

    let index = crate::search_index::SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("a", 1);
    let mut session = test_imap::session(server.clone()).await;
    let caps = imap::server_caps(&mut session).await.unwrap();
    let (folders, _) = imap::list_folders_with_status_info(&mut session, Some(caps))
        .await
        .unwrap();
    index.save_folders("a", 1, &folders).unwrap();
    for folder in ["INBOX", "[Gmail]/All Mail"] {
        crate::search_index::index_headers_resilient(
            || {
                let server = server.clone();
                async move { Ok(test_imap::session(server).await) }
            },
            &index,
            &storage,
            folder,
        )
        .await
        .unwrap();
    }

    let all_mail_ref = crate::mail_ref::MessageRef {
        account_id: "a".into(),
        receive_epoch: 1,
        folder: "[Gmail]/All Mail".into(),
        uid_validity: 9,
        uid: 1,
    };

    // 1. Archive from projected/All Mail row -> removes \Inbox via X-GM-LABELS, removes INBOX sibling, keeps All Mail!
    let archive_op = crate::operations::resolve_gmail_label_op(
        &folders,
        &all_mail_ref.folder,
        "archive",
        None,
        Some("[Gmail]/All Mail"),
    )
    .unwrap()
    .unwrap();
    let (arch_res, arch_effects, _, healthy) = crate::operations::mutate_gmail_labels_indexed(
        &mut session,
        Some(&index),
        std::slice::from_ref(&all_mail_ref),
        1,
        &archive_op,
        None,
    )
    .await;
    assert!(healthy);
    assert_eq!(arch_res[0].status, "succeeded");
    assert_eq!(
        arch_effects.inbox_unread_delta, -1,
        "archiving an unread Gmail message must decrement INBOX unread count even outside top-100 live.inbox"
    );
    let arch_inbox_rev = arch_effects
        .inbox_flags_revision
        .expect("must bump INBOX rev");
    assert_eq!(
        arch_res[0]
            .folder_revisions
            .as_ref()
            .and_then(|m| m.get("INBOX"))
            .copied(),
        Some(arch_inbox_rev),
        "ItemResult.folderRevisions.INBOX must match Event::Unread.flags_revision to prevent double decrement"
    );
    assert_eq!(
        arch_effects.local_updated_folders,
        vec!["INBOX".to_string()]
    );
    assert!(
        arch_effects.invalidated_folders.is_empty(),
        "in-place SQLite INBOX removal must emit ListIndex, not FolderChanged"
    );
    let undo_delta = arch_res[0]
        .undo
        .as_ref()
        .unwrap()
        .gmail_label_delta
        .clone()
        .unwrap();
    assert_eq!(undo_delta.add, vec!["\\Inbox".to_string()]);
    assert!(
        index
            .list_request_snapshot_with_revision(&storage, "INBOX", None, false)
            .unwrap()
            .unwrap()
            .0
            .is_empty(),
        "archiving must remove INBOX sibling row immediately"
    );
    assert_eq!(
        index
            .list_request_snapshot_with_revision(&storage, "[Gmail]/All Mail", None, false)
            .unwrap()
            .unwrap()
            .0
            .len(),
        1,
        "All Mail copy must remain intact and headers_ready"
    );

    // 2. Undo Archive -> restores \Inbox via +X-GM-LABELS.SILENT (\Inbox) and increments INBOX unread (+1)!
    let undo_op = crate::operations::GmailLabelOp {
        add: undo_delta.add,
        remove: undo_delta.remove,
        record_undo: false,
    };
    let (undo_res, undo_effects, _, _) = crate::operations::mutate_gmail_labels_indexed(
        &mut session,
        Some(&index),
        std::slice::from_ref(&all_mail_ref),
        1,
        &undo_op,
        Some(9),
    )
    .await;
    assert_eq!(undo_res[0].status, "succeeded");
    assert_eq!(
        undo_effects.inbox_unread_delta, 1,
        "undoing archive on unread Gmail mail must restore INBOX unread count (+1)"
    );
    let undo_inbox_rev = undo_effects
        .inbox_flags_revision
        .expect("must bump INBOX rev on undo");
    assert!(undo_inbox_rev > arch_inbox_rev);
    assert_eq!(
        undo_res[0]
            .folder_revisions
            .as_ref()
            .and_then(|m| m.get("INBOX"))
            .copied(),
        Some(undo_inbox_rev)
    );
    assert_eq!(undo_effects.invalidated_folders, vec!["INBOX".to_string()]);
    assert!(undo_effects.local_updated_folders.is_empty());
    assert!(
        index
            .snapshot_summary(&all_mail_ref)
            .unwrap()
            .gm_labels
            .contains(&"\\Inbox".to_string())
    );

    // Record initial LIST-STATUS skeleton meta/status for Work & Personal, then verify
    // label move invalidates stale mail_sidebar_status and computes exact projected counts!
    let rev_work = index.sidebar_status_revision("a", 1, "Work").unwrap();
    index
        .record_sidebar_status_full_if_current("a", 1, "Work", 12, 1, Some(2), Some(1), rev_work)
        .unwrap();
    let rev_personal = index.sidebar_status_revision("a", 1, "Personal").unwrap();
    index
        .record_sidebar_status_full_if_current(
            "a",
            1,
            "Personal",
            14,
            0,
            Some(1),
            Some(1),
            rev_personal,
        )
        .unwrap();

    // 3. Move projected row from view_folder="Work" to target="Personal" -> +Personal, -Work
    let move_op = crate::operations::resolve_gmail_label_op(
        &folders,
        &all_mail_ref.folder,
        "move",
        Some("Personal"),
        Some("Work"),
    )
    .unwrap()
    .unwrap();
    let (move_res, _, _, _) = crate::operations::mutate_gmail_labels_indexed(
        &mut session,
        Some(&index),
        std::slice::from_ref(&all_mail_ref),
        1,
        &move_op,
        Some(9),
    )
    .await;
    assert_eq!(move_res[0].status, "succeeded");
    let work_counts = index.sidebar_folder_counts("a", 1, "Work").unwrap();
    assert_eq!(work_counts.total.value, Some(0));
    assert!(work_counts.total.exact);
    let personal_counts = index.sidebar_folder_counts("a", 1, "Personal").unwrap();
    assert_eq!(personal_counts.total.value, Some(1));
    assert!(personal_counts.total.exact);
    assert!(
        index
            .list_request_snapshot_with_revision(&storage, "Work", None, false)
            .unwrap()
            .unwrap()
            .0
            .is_empty()
    );
    assert_eq!(
        index
            .list_request_snapshot_with_revision(&storage, "Personal", None, false)
            .unwrap()
            .unwrap()
            .0
            .len(),
        1
    );

    // 4. Re-index INBOX then Trash from All Mail -> removes BOTH All Mail and INBOX siblings!
    crate::search_index::index_headers_resilient(
        || {
            let server = server.clone();
            async move { Ok(test_imap::session(server).await) }
        },
        &index,
        &storage,
        "INBOX",
    )
    .await
    .unwrap();
    let (trash_res, effects, _, healthy) = crate::operations::mutate_batch_indexed_detailed(
        &mut session,
        Some(&index),
        std::slice::from_ref(&all_mail_ref),
        1,
        "trash",
        None,
        Some("[Gmail]/Trash"),
        false,
        None,
        None,
        caps,
        &folders,
    )
    .await;
    assert!(healthy);
    assert_eq!(trash_res[0].status, "succeeded");
    assert_eq!(effects.removed_inbox_gm_msgids, vec!["777001".to_string()]);
    assert_eq!(
        effects.inbox_unread_delta, -1,
        "trashing unread Gmail message from All Mail must decrement INBOX unread count (-1)"
    );
    assert_eq!(
        trash_res[0]
            .folder_revisions
            .as_ref()
            .and_then(|m| m.get("INBOX"))
            .copied(),
        effects.inbox_flags_revision
    );
    assert!(effects.inbox_flags_revision.is_some());
    assert_eq!(effects.local_updated_folders, vec!["INBOX".to_string()]);
    assert!(effects.invalidated_folders.is_empty());
    assert!(
        index
            .list_request_snapshot_with_revision(&storage, "INBOX", None, false)
            .unwrap()
            .unwrap()
            .0
            .is_empty(),
        "trashing Gmail message from All Mail must remove INBOX sibling too"
    );
    assert!(
        index
            .list_request_snapshot_with_revision(&storage, "Personal", None, false)
            .unwrap()
            .unwrap()
            .0
            .is_empty(),
        "trashed message must disappear from projected label views"
    );
}

#[tokio::test]
async fn standard_imap_never_receives_gmail_or_condstore_tokens_across_sync_read_and_ops() {
    // Note: test_imap returns BAD if X-GM-* is ever requested when X-GM-EXT-1 is absent!
    let server = test_imap::state(
        "IMAP4rev1 IDLE MOVE UIDPLUS",
        &[("INBOX", 3), ("Archive", 5), ("Trash", 6)],
    );
    {
        let mut s = server.lock().unwrap();
        s.set_mailbox_attrs("Archive", &["\\Archive"]);
        s.set_mailbox_attrs("Trash", &["\\Trash"]);
        s.add("INBOX", &raw("std-1", 1), &[]);
        s.add("INBOX", &raw("std-2-unread", 2), &[]);
        s.add("Archive", &raw("std-arch", 2), &[]);
    }

    let index = crate::search_index::SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("a", 1);
    let mut session = test_imap::session(server.clone()).await;
    let caps = imap::server_caps(&mut session).await.unwrap();
    assert!(!caps.gmail_ext && !caps.condstore && !caps.list_status);
    let (folders, _) = imap::list_folders_with_status_info(&mut session, Some(caps))
        .await
        .unwrap();
    index.save_folders("a", 1, &folders).unwrap();

    for folder in ["INBOX", "Archive"] {
        crate::search_index::index_headers_resilient(
            || {
                let server = server.clone();
                async move { Ok(test_imap::session(server).await) }
            },
            &index,
            &storage,
            folder,
        )
        .await
        .unwrap();
    }

    server
        .lock()
        .unwrap()
        .add("Archive", &raw("std-arch-today", 0), &[]);
    let delta =
        crate::search_index::sync_folder_delta(&mut session, &index, &storage, "Archive", caps)
            .await
            .unwrap();
    assert_eq!(delta.added, 1);

    let inbox_msg = crate::mail_ref::MessageRef {
        account_id: "a".into(),
        receive_epoch: 1,
        folder: "INBOX".into(),
        uid_validity: 3,
        uid: 1,
    };
    index.mark_auto_read_local(&inbox_msg).unwrap();
    let due = index
        .due_pending_flags("a", 1, chrono::Utc::now().timestamp_millis())
        .unwrap();
    crate::mail_read_commands::flush_pending_group_with_session(
        &mut session,
        &index,
        "a",
        1,
        "INBOX",
        3,
        &due,
        None,
    )
    .await
    .unwrap();

    let (arch_res, arch_seen_fx, _, healthy) = crate::operations::mutate_batch_indexed_detailed(
        &mut session,
        Some(&index),
        std::slice::from_ref(&inbox_msg),
        1,
        "archive",
        None,
        Some("Archive"),
        false,
        None,
        None,
        caps,
        &folders,
    )
    .await;
    assert!(healthy && arch_res[0].status == "succeeded");
    assert_eq!(arch_seen_fx.inbox_unread_delta, 0);

    let inbox_unread_msg = crate::mail_ref::MessageRef {
        uid: 2,
        ..inbox_msg
    };
    let (arch_unread_res, arch_unread_fx, _, healthy) =
        crate::operations::mutate_batch_indexed_detailed(
            &mut session,
            Some(&index),
            std::slice::from_ref(&inbox_unread_msg),
            1,
            "archive",
            None,
            Some("Archive"),
            false,
            None,
            Some(3),
            caps,
            &folders,
        )
        .await;
    assert!(healthy && arch_unread_res[0].status == "succeeded");
    assert_eq!(
        arch_unread_fx.inbox_unread_delta, -1,
        "archiving unread INBOX item must compute -1 delta from index/preflight without relying on live.inbox"
    );
    assert!(arch_unread_fx.inbox_flags_revision.is_some());
    assert_eq!(
        arch_unread_res[0].flags_revision,
        arch_unread_fx.inbox_flags_revision
    );

    let cmds = server.lock().unwrap().commands.clone();
    assert!(
        cmds.iter().all(|c| {
            !c.contains("X-GM-") && !c.contains("CHANGEDSINCE") && !c.contains("HIGHESTMODSEQ")
        }),
        "standard IMAP server must never receive Gmail or CONDSTORE extensions: {cmds:?}"
    );
}

#[tokio::test]
async fn inbox_flag_suppression_tracks_remote_expunge_gmail_labels_and_pending_auto_read() {
    let server = test_imap::state(
        "IMAP4rev1 MOVE UIDPLUS CONDSTORE X-GM-EXT-1",
        &[("INBOX", 7), ("[Gmail]/All Mail", 9)],
    );
    {
        let mut s = server.lock().unwrap();
        s.set_mailbox_attrs("[Gmail]/All Mail", &["\\All"]);
        for i in 1..=3 {
            let m = raw(&format!("mail-{i}"), 0);
            s.add_gmail("INBOX", &m, &[], 5000 + i, 6000 + i, &["\\Inbox"]);
            s.add_gmail(
                "[Gmail]/All Mail",
                &m,
                &[],
                5000 + i,
                6000 + i,
                &["\\Inbox"],
            );
        }
    }

    let index = crate::search_index::SearchIndex::in_memory().unwrap();
    let storage = crate::mail_ref::namespace("a", 1);
    let mut session = test_imap::session(server.clone()).await;
    let caps = imap::server_caps(&mut session).await.unwrap();
    let (folders, _) = imap::list_folders_with_status_info(&mut session, Some(caps))
        .await
        .unwrap();
    index.save_folders("a", 1, &folders).unwrap();
    for folder in ["INBOX", "[Gmail]/All Mail"] {
        crate::search_index::index_headers_resilient(
            || {
                let server = server.clone();
                async move { Ok(test_imap::session(server).await) }
            },
            &index,
            &storage,
            folder,
        )
        .await
        .unwrap();
    }

    session.select("INBOX").await.unwrap();
    let mut cursor = Cursor {
        uid_validity: 7,
        min_uid: 1,
        last_uid: 3,
        ..Default::default()
    };

    async fn poll_once(
        index: &crate::search_index::SearchIndex,
        storage: &str,
        caps: imap::ServerCaps,
        session: &mut async_imap::Session<tokio::io::DuplexStream>,
        cursor: &mut Cursor,
    ) -> (Option<Vec<imap::FlagState>>, Option<usize>) {
        let rev = index.flags_revision(storage, "INBOX");
        let full_caps = imap::ServerCaps {
            condstore: false,
            ..caps
        };
        let mut items =
            imap::fetch_flags_with_caps(session, &format!("{}:*", cursor.min_uid), full_caps, None)
                .await
                .unwrap();
        let (current, updates) = index
            .update_flag_states_if_current(storage, "INBOX", cursor.uid_validity, rev, &items)
            .unwrap();
        assert!(current);
        for u in updates {
            if imap::mailbox_eq(&u.folder, "INBOX")
                && let Some(target) = items.iter_mut().find(|i| i.uid == u.uid)
            {
                target.seen = u.seen;
                target.flagged = u.flagged;
                if u.gm_labels.is_some() {
                    target.gm_labels = u.gm_labels;
                }
            }
        }
        let emitted_flags = cursor.take_flags_to_emit(Some(rev), items);
        let unseen = session
            .status("INBOX", "(UNSEEN)")
            .await
            .unwrap()
            .unseen
            .unwrap() as usize;
        let emitted_unread = cursor
            .should_emit_unread(unseen, Some(rev))
            .then_some(unseen);
        (emitted_flags, emitted_unread)
    }

    // 1. Initial sync emits both Flags and Unread; quiet repeat suppresses both
    let (flags1, unread1) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert_eq!(flags1.as_ref().map(Vec::len), Some(3));
    assert_eq!(unread1, Some(3));

    let (flags2, unread2) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert!(flags2.is_none(), "quiet repeat must suppress Event::Flags");
    assert!(
        unread2.is_none(),
        "quiet repeat must suppress Event::Unread"
    );

    // 2. Remote Gmail label change triggers Event::Flags while unread stays suppressed
    crate::download_protocol::checked_command(
        &mut session,
        "UID STORE 2 +X-GM-LABELS.SILENT (\\Important)",
    )
    .await
    .unwrap();
    let (flags3, unread3) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert!(
        flags3.is_some(),
        "remote Gmail label change must emit Event::Flags"
    );
    assert!(
        unread3.is_none(),
        "label change without unread change must suppress Event::Unread"
    );

    // 3. Remote expunge of UID 1 triggers both Event::Flags (missing UID) and Event::Unread (3 -> 2)
    crate::download_protocol::checked_command(
        &mut session,
        "UID STORE 1 +FLAGS.SILENT (\\Deleted)",
    )
    .await
    .unwrap();
    crate::download_protocol::checked_command(&mut session, "UID EXPUNGE 1")
        .await
        .unwrap();
    let (flags4, unread4) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert_eq!(
        flags4
            .as_ref()
            .map(|items| items.iter().map(|i| i.uid).collect::<Vec<_>>()),
        Some(vec![2, 3]),
        "remote expunge must emit updated FlagState list"
    );
    assert_eq!(unread4, Some(2));

    // 4. Remote flag flip (\Seen on UID 3) triggers both Event::Flags and Event::Unread (2 -> 1)
    crate::download_protocol::checked_command(&mut session, "UID STORE 3 +FLAGS.SILENT (\\Seen)")
        .await
        .unwrap();
    let (flags4b, unread4b) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert!(
        flags4b
            .as_ref()
            .and_then(|items| items.iter().find(|f| f.uid == 3))
            .is_some_and(|f| f.seen),
        "remote \\Seen flag flip must emit updated FlagState"
    );
    assert_eq!(unread4b, Some(1));

    // 5. Local auto-read bumps flags_revision, shields SQLite seen=true, and re-emits on rev bump
    let msg2 = crate::mail_ref::MessageRef {
        account_id: "a".into(),
        receive_epoch: 1,
        folder: "INBOX".into(),
        uid_validity: 7,
        uid: 2,
    };
    let (_, _) = index.mark_auto_read_local(&msg2).unwrap();
    let (flags5, unread5) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert!(
        flags5.is_some(),
        "flags_revision bump must re-emit Event::Flags"
    );
    assert!(
        index.snapshot_summary(&msg2).unwrap().seen,
        "pending auto-read override must shield local SQLite seen=true against passive server refresh"
    );
    assert!(
        unread5.is_some(),
        "flags_revision bump must re-emit Event::Unread"
    );

    // 6. Repeat at same revision suppresses again
    let (flags6, unread6) = poll_once(&index, &storage, caps, &mut session, &mut cursor).await;
    assert!(flags6.is_none());
    assert!(unread6.is_none());
}
