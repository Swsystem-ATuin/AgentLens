use super::*;
use crate::sources::chatgpt;

pub(super) async fn ingest(
    pool: &SqlitePool,
    root: &Path,
    run: i64,
    policy: &crate::redaction::Policy,
) -> Result<IngestReport> {
    let mut transaction = pool.begin().await.context("begin ChatGPT import")?;
    policy.validate_connection(&mut transaction).await?;
    let previous: Option<String> = sqlx::query_scalar(
        "SELECT source_layout FROM ingest_runs WHERE status='complete' ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&mut *transaction)
    .await?;
    ensure!(
        previous.as_deref().is_none_or(|s| s == "chatgpt-export"),
        "source layout does not match; run rebuild"
    );
    let (instance, key) =
        ensure_instance(&mut transaction, "chatgpt", "ChatGPT", "", "", root).await?;
    let sanitizer = policy.for_source(&key);
    sanitizer.check_locator(&root.to_string_lossy())?;
    // The export is one atomic snapshot; a bad chunk must retain the previous projection.
    let source_id: i64 = sqlx::query_scalar("INSERT INTO source_files(instance_id,ingest_run_id,path,kind,parse_status) VALUES(?,?,?,'export','parsing') ON CONFLICT(path) DO UPDATE SET ingest_run_id=excluded.ingest_run_id,parse_status='parsing' RETURNING id")
        .bind(instance).bind(run).bind(root.to_string_lossy().as_ref()).fetch_one(&mut *transaction).await?;
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let path = root.to_owned();
    let reader = tokio::task::spawn_blocking(move || {
        chatgpt::read(&path, |chunk| {
            sender.blocking_send(chunk).context("deliver ChatGPT chunk")
        })
    });
    let mut report = IngestReport {
        files_seen: 1,
        ..Default::default()
    };
    let mut seen = HashSet::new();
    while let Some(chunk) = receiver.recv().await {
        for conversation in chunk {
            let Some(external) = conversation["id"]
                .as_str()
                .or_else(|| conversation["conversation_id"].as_str())
            else {
                report.errors += 1;
                continue;
            };
            // Shared-conversation summaries have no transcript and are not sessions.
            if conversation.get("mapping").is_none() {
                continue;
            }
            if !seen.insert(external.to_owned()) {
                continue;
            }
            let records = match chatgpt::records(&conversation) {
                Ok(records) => records,
                Err(_) => {
                    report.errors += 1;
                    continue;
                }
            };
            sanitizer.check_locator(external)?;
            let secrets = sanitizer.secrets(&conversation.to_string());
            let title =
                sanitizer.text(conversation["title"].as_str().unwrap_or(external), &secrets);
            let raw = sanitizer.text(
                &serde_json::json!({"id": external, "title": title}).to_string(),
                &secrets,
            );
            let model = sanitizer.optional(
                conversation["default_model_slug"]
                    .as_str()
                    .map(str::to_owned),
                &secrets,
            );
            let session: i64 = sqlx::query_scalar("INSERT INTO sessions(instance_id,source_file_id,external_id,stable_id,started_at,model,status,title,derived_title,raw_metadata) VALUES(?,?,?,?,?,?,'unknown',?,?,?) ON CONFLICT(instance_id,external_id) DO UPDATE SET source_file_id=excluded.source_file_id,started_at=excluded.started_at,model=excluded.model,title=excluded.title,derived_title=excluded.derived_title,raw_metadata=excluded.raw_metadata RETURNING id")
                .bind(instance).bind(source_id).bind(external).bind(crate::identity::session_id(&key, external))
                .bind(chatgpt::timestamp(&conversation["create_time"])).bind(model).bind(&title).bind(&title).bind(raw)
                .fetch_one(&mut *transaction).await.context("insert ChatGPT session")?;
            for table in [
                "messages",
                "tool_calls",
                "usage_events",
                "session_usage",
                "turn_events",
                "turns",
            ] {
                sqlx::query(&format!("DELETE FROM {table} WHERE session_id=?"))
                    .bind(session)
                    .execute(&mut *transaction)
                    .await?;
            }
            let mut records = SourceRecords::Buffered(
                records
                    .into_iter()
                    .enumerate()
                    .map(|(i, r)| (i as i64, r))
                    .collect(),
            );
            let (messages, tools, _) =
                import_records(&mut transaction, session, &mut records, &sanitizer).await?;
            report.sessions += 1;
            report.messages += messages;
            report.tool_calls += tools;
        }
    }
    reader.await.context("join ChatGPT export reader")??;
    // If a record lacks an identity, pruning cannot safely distinguish deletion from corruption.
    if report.errors == 0 {
        let previous: Vec<(i64, String)> =
            sqlx::query_as("SELECT id,external_id FROM sessions WHERE instance_id=?")
                .bind(instance)
                .fetch_all(&mut *transaction)
                .await?;
        for (id, external) in previous {
            if !seen.contains(&external) {
                report.removed_sessions += sqlx::query("DELETE FROM sessions WHERE id=?")
                    .bind(id)
                    .execute(&mut *transaction)
                    .await?
                    .rows_affected();
            }
        }
    }
    let partial = report.errors > 0;
    report.partial_files = usize::from(partial);
    sqlx::query("UPDATE source_files SET parse_status=?,parse_error=?,parser_version=1,observed_at=CURRENT_TIMESTAMP WHERE id=?")
        .bind(if partial { "partial" } else { "ok" }).bind(if partial { Some("malformed_conversation") } else { None })
        .bind(source_id).execute(&mut *transaction).await?;
    sqlx::query("INSERT INTO index_metadata(key,value) VALUES('redaction_policy',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind(&policy.fingerprint).execute(&mut *transaction).await?;
    for (rule, count) in sanitizer.counts() {
        sqlx::query("INSERT INTO redaction_audit(ingest_run_id,source_key,policy_version,rule_id,replacement_count) VALUES(?,?,?,?,?)")
            .bind(run).bind(&key).bind(&policy.fingerprint).bind(rule).bind(count.min(i64::MAX as u64) as i64).execute(&mut *transaction).await?;
    }
    sqlx::query("UPDATE ingest_runs SET source_layout='chatgpt-export',finished_at=CURRENT_TIMESTAMP,status='complete',files_seen=1,errors=? WHERE id=?")
        .bind(report.errors as i64).bind(run).execute(&mut *transaction).await?;
    transaction
        .commit()
        .await
        .context("commit ChatGPT import")?;
    Ok(report)
}
