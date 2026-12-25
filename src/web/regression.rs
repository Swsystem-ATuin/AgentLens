use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Request, header},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

struct CapturedLogWriter(Arc<Mutex<Vec<u8>>>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CapturedLogWriter(Arc::clone(&self.0))
    }
}

impl Write for CapturedLogWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl CapturedLogs {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

async fn seeded_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        "
        INSERT INTO agents VALUES(1,'codex','Synthetic Codex');
        INSERT INTO hosts VALUES(1,'host-a'),(2,'host-b');
        INSERT INTO users VALUES(1,1,'user-a'),(2,2,'user-b');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'synthetic-a'),(2,1,2,'synthetic-b');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,started_at,model,status,cwd) VALUES
          (1,1,'session-a','1','Session A','2026-01-01','model-a','complete','/synthetic/a'),
          (2,2,'session-b','2','Session B','2026-01-02','model-b','aborted','/synthetic/b'),
          (3,1,'session-c','3','Session C','2026-01-03','model-b','unknown','/synthetic/c');
        INSERT INTO messages(session_id,sequence,role,content) VALUES
          (1,3,'assistant','second reply [access file](/srv/synthetic/access-password) [Compose stack](/srv/synthetic/compose.yml) [web](https://example.invalid/setup)'),
          (1,0,'developer','<multi_agent_role>ordinarymatch setup</multi_agent_role>'),
          (1,4,'user','**bold** <script>needle & unsafe</script> [bad](javascript:alert(1)) ![remote](https://example.invalid/pixel.png)

| A | B |
| - | - |
| one | two |

```rust
fn demo() {}
```'),
          (1,2,'assistant','first reply'),
          (1,1,'user','synthetic request ordinarymatch');
    ",
    )
    .execute(&pool)
    .await
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

async fn tool_timeline_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'codex','Synthetic Codex');
        INSERT INTO hosts VALUES(1,'host-a');
        INSERT INTO users VALUES(1,1,'user-a');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'synthetic-a');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,started_at) VALUES
          (1,1,'timeline','timeline','Tool timeline','2026-01-01');
        INSERT INTO messages(session_id,sequence,role,content) VALUES
          (1,0,'user','initial ordinary conversation'),
          (1,9,'assistant','resumed ordinary conversation');
        INSERT INTO tool_calls(id,session_id,sequence,call_id,tool_name,arguments,status,kind) VALUES
          (1,1,1,'observed','shell','<unsafe> {not json','called','tool'),
          (2,1,3,'question','request_user_input','{"questions":[{"question":"Proceed?"}]}','called','user_input'),
          (3,1,5,'failed','runner','{"task":"synthetic"}','called','tool'),
          (4,1,7,'aborted','request_user_input','question without answer','called','user_input'),
          (5,1,10,'long','shell','placeholder','called','tool');
        INSERT INTO tool_results(session_id,source_sequence,timestamp,call_id,tool_call_id,output,outcome) VALUES
          (1,2,'2026-01-01T00:00:02Z','observed',1,'plain result','observed'),
          (1,4,'2026-01-01T00:00:04Z','question',2,'{"answers":{"Proceed?":"yes"}}','observed'),
          (1,6,'2026-01-01T00:00:06Z','failed',3,'{"is_error":true,"message":"failed safely"}','failed'),
          (1,8,'2026-01-01T00:00:08Z','orphan',NULL,'orphan output','observed'),
          (1,11,'2026-01-01T00:00:11Z','long',5,'placeholder','observed');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let long_arguments = format!("{}ARGUMENT_TAIL", "a".repeat(20_000));
    let long_output = format!("{}OUTPUT_TAIL", "o".repeat(20_000));
    sqlx::query("UPDATE tool_calls SET arguments=? WHERE id=5")
        .bind(long_arguments)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tool_results SET output=? WHERE source_sequence=11")
        .bind(long_output)
        .execute(&pool)
        .await
        .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

async fn bounded_tool_timeline_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO agents VALUES(1,'codex','Synthetic Codex');
         INSERT INTO hosts VALUES(1,'host-a');
         INSERT INTO users VALUES(1,1,'user-a');
         INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'synthetic-a');
         INSERT INTO sessions(id,instance_id,external_id,stable_id,title) VALUES(1,1,'bounded-tools','bounded-tools','Bounded tools');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut transaction = pool.begin().await.unwrap();
    for index in 0..30_i64 {
        let call_id = format!("call-{index}");
        let call = sqlx::query(
            "INSERT INTO tool_calls(session_id,sequence,call_id,tool_name,arguments,status,kind) VALUES(1,?,?,?,?,'called','tool') RETURNING id",
        )
        .bind(index * 2)
        .bind(&call_id)
        .bind(format!("tool-{index}"))
        .bind(format!("request-{index}-{}", "x".repeat(5_000)))
        .fetch_one(&mut *transaction)
        .await
        .unwrap();
        let tool_call_id: i64 = sqlx::Row::get(&call, 0);
        sqlx::query(
            "INSERT INTO tool_results(session_id,source_sequence,call_id,tool_call_id,output,outcome) VALUES(1,?,?,?,?,'observed')",
        )
        .bind(index * 2 + 1)
        .bind(call_id)
        .bind(tool_call_id)
        .bind(format!("result-{index}-{}", "y".repeat(5_000)))
        .execute(&mut *transaction)
        .await
        .unwrap();
    }
    transaction.commit().await.unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

async fn navigation_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'codex','Codex'),(2,'other-agent','Other agent');
        INSERT INTO hosts VALUES(1,'linux'),(2,'windows');
        INSERT INTO users VALUES(1,1,'user'),(2,2,'user');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home,source_key) VALUES
          (1,1,1,'linux-home','source-linux'),(2,2,2,'windows-home','source-windows');
        INSERT INTO ingest_runs(id,finished_at,status,source_layout) VALUES(1,CURRENT_TIMESTAMP,'complete','host-user');
        INSERT INTO source_files(id,instance_id,ingest_run_id,path,kind,parse_status) VALUES
          (1,1,1,'active-one','sessions','ok'),
          (2,1,1,'archived-two','archived_sessions','ok'),
          (3,2,1,'active-three','sessions','ok'),
          (4,2,1,'active-four','sessions','ok'),
          (5,1,1,'active-offset','sessions','ok');
        INSERT INTO sessions(id,instance_id,source_file_id,external_id,stable_id,title,started_at,ended_at,cwd,model,status) VALUES
          (1,1,1,'one','session-one','Root work','2026-01-01T22:00:00Z','2026-01-01T23:30:00Z','/work/mono/docs','model-a','complete'),
          (2,1,2,'two','session-two','API work','2026-01-02T10:00:00Z',NULL,'/work/mono/services/api/src','model-a','complete'),
          (3,2,3,'three','session-z','Windows newest Z','2026-01-03T12:00:00Z',NULL,'C:\Work\Repo\Apps\UI\src','model-b','unknown'),
          (4,2,4,'four','session-a','Windows newest A','2026-01-03T12:00:00Z',NULL,'c:/work/repo/other','model-b','unknown'),
          (5,2,NULL,'five','session-missing','Missing metadata',NULL,NULL,NULL,NULL,NULL),
          (6,1,5,'six','session-offset','Offset timestamp','2026-01-03T13:00:00+02:00',NULL,'/work/mono/offset','model-a','complete');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let projects_path = dir.path().join("projects.json");
    std::fs::write(
        &projects_path,
        r#"{
          "timezone":"+01:00",
          "projects":[
            {"name":"Mono","host":"linux","root":"/work/mono","subprojects":[{"name":"API","path":"services/api"}]},
            {"name":"Windows Repo","host":"windows","root":"C:\\Work\\Repo","subprojects":[{"name":"UI","path":"Apps\\UI"}]}
          ]
        }"#,
    )
    .unwrap();
    let projects = crate::projects::ProjectConfig::load(Some(&projects_path)).unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router_with_projects(
        pool,
        crate::auth::Credentials::load(&auth).unwrap(),
        projects,
    );
    (dir, app)
}

async fn cron_filter_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'hermes','Hermes Agent');
        INSERT INTO hosts VALUES(1,'synthetic-host');
        INSERT INTO users VALUES(1,1,'synthetic-user');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home,source_key)
          VALUES(1,1,1,'synthetic-home','synthetic-source');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,started_at,status,raw_metadata) VALUES
          (1,1,'ordinary','ordinary-session','Ordinary Hermes session','2026-01-01T00:00:00Z','complete',json_object('type','hermes_state_session','source','cli')),
          (2,1,'cron-output','cron-with-output','Cron artifact with output','2026-01-02T00:00:00Z','complete',json_object('type','hermes_cron_output','has_output',1)),
          (3,1,'cron-empty','cron-without-output','Cron artifact without output','2026-01-03T00:00:00Z','complete',json_object('type','hermes_cron_output','has_output',0)),
          (4,1,'state-cron-empty','state-cron-without-output','State cron without output','2026-01-04T00:00:00Z','complete',json_object('type','hermes_state_session','source','cron')),
          (5,1,'state-cron-output','state-cron-with-output','State cron with output','2026-01-05T00:00:00Z','complete',json_object('type','hermes_state_session','source','cron'));
        INSERT INTO messages(session_id,sequence,role,content) VALUES
          (1,0,'user','Synthetic ordinary request'),
          (2,0,'assistant','Synthetic cron artifact output'),
          (3,0,'assistant','Script gate returned `wakeAgent=false` — agent skipped.'),
          (4,0,'user','Synthetic scheduled prompt'),
          (5,0,'user','Synthetic scheduled prompt'),
          (5,1,'assistant','Synthetic scheduled output');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

async fn usage_dashboard_app() -> (tempfile::TempDir, SqlitePool, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'codex','Codex');
        INSERT INTO hosts VALUES(1,'alpha'),(2,'beta');
        INSERT INTO users VALUES(1,1,'one'),(2,2,'two');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES
          (1,1,1,'alpha-home'),(2,1,2,'beta-home');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,cwd,model) VALUES
          (1,1,'one','usage-one','Usage one','/work/repo/component','model-a'),
          (2,2,'two','usage-two','Usage two','/elsewhere',NULL),
          (3,1,'three','usage-three','January usage','/work/repo','model-b'),
          (4,1,'hidden','usage-hidden','Hidden usage','/work/repo','codex-auto-review-private');
        INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,delta_input_tokens,delta_output_tokens,delta_cached_input_tokens,delta_reasoning_output_tokens,delta_total_tokens,cumulative_present,has_missing) VALUES
          (1,1,1,'2026-01-31T23:30:00Z',100,20,40,5,120,1,0),
          (1,2,1,'2026-02-02T10:00:00Z',50,10,10,NULL,60,1,0),
          (2,1,1,'2026-02-03T12:00:00Z',0,7,0,NULL,7,1,0),
          (2,2,1,NULL,999,999,999,NULL,1998,1,1),
          (3,1,1,'2026-01-30T10:00:00Z',25,5,5,1,30,1,0),
          (4,1,1,'2026-02-03T12:00:00Z',5000,5000,5000,5000,10000,1,0);
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let projects_path = dir.path().join("projects.json");
    std::fs::write(
        &projects_path,
        r#"{"timezone":"+01:00","projects":[{"name":"Fixture project","host":"alpha","root":"/work/repo"}]}"#,
    )
    .unwrap();
    let projects = crate::projects::ProjectConfig::load(Some(&projects_path)).unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router_with_projects(
        pool.clone(),
        crate::auth::Credentials::load(&auth).unwrap(),
        projects,
    );
    (dir, pool, app)
}

async fn turn_history_app() -> (tempfile::TempDir, SqlitePool, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'codex','Codex');
        INSERT INTO hosts VALUES(1,'host');
        INSERT INTO users VALUES(1,1,'user');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'home');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,model) VALUES
          (1,1,'turns','turn-history','Synthetic turn history','initial-model');
        INSERT INTO turns(session_id,ordinal,turn_id,start_sequence,start_timestamp,start_kind,end_sequence,end_timestamp,outcome,resumed,requested_model,requested_model_sequence,observed_model,observed_model_sequence) VALUES
          (1,1,'turn-one',1,'2026-01-01T00:00:00Z','requested_model',6,'2026-01-01T00:01:02Z','complete',0,'requested-a2',2,'served-b',3),
          (1,2,'turn-two',7,'2026-01-03T00:00:00Z','requested_model',9,'2026-01-02T00:00:00Z','interrupted',1,'requested-c',7,NULL,NULL),
          (1,3,NULL,10,'2026-01-04T00:00:00Z','user_activity',NULL,NULL,'unclosed',1,NULL,NULL,NULL,NULL),
          (1,4,NULL,NULL,NULL,'unknown',12,'2026-01-05T00:00:00Z','complete',0,NULL,NULL,NULL,NULL);
        INSERT INTO turn_events(session_id,turn_ordinal,source_sequence,timestamp,kind,turn_id,requested_model,served_model,is_resumption,is_model_change,raw_json) VALUES
          (1,1,1,'2026-01-01T00:00:00Z','requested_model','turn-one','requested-a',NULL,0,0,'{}'),
          (1,1,2,'2026-01-01T00:00:01Z','requested_model','turn-one','requested-a2',NULL,0,1,'{}'),
          (1,1,3,'2026-01-01T00:00:02Z','served_model_fallback','turn-one','requested-a2','served-b',0,0,'{}'),
          (1,1,6,'2026-01-01T00:01:02Z','completed','turn-one',NULL,NULL,0,0,'{}'),
          (1,2,7,'2026-01-03T00:00:00Z','requested_model','turn-two','requested-c',NULL,1,0,'{}'),
          (1,2,9,'2026-01-02T00:00:00Z','interrupted','turn-two',NULL,NULL,0,0,'{}'),
          (1,3,10,'2026-01-04T00:00:00Z','user_activity',NULL,NULL,NULL,1,0,'{}'),
          (1,4,12,'2026-01-05T00:00:00Z','completed',NULL,NULL,NULL,0,0,'{}');
        INSERT INTO tool_calls(id,session_id,sequence,call_id,tool_name,status,turn_ordinal) VALUES
          (1,1,3,'ok','one','called',1),(2,1,4,'failed','two','called',1),(3,1,8,'unknown','three','called',2);
        INSERT INTO tool_results(session_id,source_sequence,call_id,tool_call_id,outcome,turn_ordinal) VALUES
          (1,4,'ok',1,'observed',1),(1,5,'failed',2,'failed',1);
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool.clone(), crate::auth::Credentials::load(&auth).unwrap());
    (dir, pool, app)
}

async fn diagnostics_app() -> (tempfile::TempDir, SqlitePool, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'codex','Codex');
        INSERT INTO hosts VALUES(1,'synthetic-host');
        INSERT INTO users VALUES(1,1,'synthetic-user');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'home');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,model) VALUES
          (1,1,'diagnostics','diagnostics','Diagnostics <safe>','visible-model'),
          (2,1,'hidden','hidden-diagnostics','Hidden diagnostics','codex-auto-review-hidden');
        INSERT INTO turns(session_id,ordinal,start_sequence,start_timestamp,start_kind,end_sequence,end_timestamp,outcome) VALUES
          (1,1,1,'2020-01-01T00:00:00Z','started',2,'2020-01-01T00:01:00Z','interrupted'),
          (1,2,7,'2020-01-01T00:02:00Z','user_activity',NULL,NULL,'unclosed'),
          (2,1,1,'2020-01-01T00:00:00Z','started',2,'2020-01-01T00:01:00Z','interrupted');
        INSERT INTO turn_events(session_id,turn_ordinal,source_sequence,timestamp,kind) VALUES
          (1,1,1,'2020-01-01T00:00:00Z','started'),
          (1,1,2,'2020-01-01T00:01:00Z','interrupted'),
          (1,2,7,'2020-01-01T00:02:00Z','user_activity');
        INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,context_window,context_tokens,rate_limit_id,primary_used_percent,primary_window_minutes,primary_resets_at,primary_resets_in_seconds,secondary_used_percent,secondary_window_minutes,secondary_resets_at,has_inconsistent,raw_json) VALUES
          (1,3,1,'2020-01-01T00:01:10Z',100000,60000,'synthetic-scope',88.0,300,NULL,60,42.0,10080,4102444800,1,'{}'),
          (2,3,1,'2020-01-01T00:01:10Z',999999,999999,'hidden-scope',99.0,300,1,NULL,NULL,NULL,NULL,1,'{}');
        INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,rate_limit_name,primary_used_percent,primary_window_minutes,primary_resets_at,has_missing,raw_json) VALUES
          (1,4,1,datetime('now'),'recent-scope',25.0,300,unixepoch('now')+3600,1,'{}');
        INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,context_window,context_tokens,primary_used_percent,raw_json) VALUES
          (1,8,1,datetime('now'),100000,120000,120.0,'{}');
        INSERT INTO tool_calls(id,session_id,sequence,call_id,tool_name,status,kind) VALUES
          (1,1,5,'failed','synthetic','failed','tool'),(2,2,5,'hidden','synthetic','failed','tool');
        INSERT INTO tool_results(session_id,source_sequence,timestamp,call_id,tool_call_id,outcome) VALUES
          (1,6,'2020-01-01T00:01:30Z','failed',1,'failed'),(2,6,'2020-01-01T00:01:30Z','hidden',2,'failed');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool.clone(), crate::auth::Credentials::load(&auth).unwrap());
    (dir, pool, app)
}

async fn postmortem_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'PRIVATE_AGENT_KIND','PRIVATE_AGENT_NAME');
        INSERT INTO hosts VALUES(1,'PRIVATE_HOST');
        INSERT INTO users VALUES(1,1,'PRIVATE_USER');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'/PRIVATE_HOME');
        INSERT INTO ingest_runs(id,status) VALUES(1,'complete');
        INSERT INTO source_files(id,instance_id,ingest_run_id,path,kind,size_bytes,parse_status,parse_error) VALUES(1,1,1,'/PRIVATE_PATH','sessions',1,'partial','PRIVATE_PARSE_DETAIL');
        INSERT INTO sessions(id,instance_id,source_file_id,external_id,stable_id,title,cwd,model,status,raw_metadata) VALUES(1,1,1,'PRIVATE_NATIVE','postmortem','PRIVATE_TITLE','/PRIVATE_PROJECT','PRIVATE_MODEL','unknown','PRIVATE_CREDENTIAL');
        INSERT INTO messages(session_id,sequence,role,content,raw_json) VALUES(1,1,'user','PRIVATE_PROMPT and PRIVATE_CODE','PRIVATE_MESSAGE_RAW');
        INSERT INTO turns(session_id,ordinal,start_sequence,start_kind,end_sequence,outcome,resumed,requested_model,observed_model) VALUES
          (1,1,1,'started',2,'complete',0,'PRIVATE_MODEL_A',NULL),
          (1,2,NULL,'unknown',3,'interrupted',1,'PRIVATE_MODEL_B','PRIVATE_SERVED_MODEL'),
          (1,3,4,'user_activity',NULL,'unclosed',0,NULL,NULL);
        INSERT INTO turn_events(session_id,turn_ordinal,source_sequence,kind,requested_model,served_model,is_model_change,raw_json) VALUES
          (1,1,1,'requested_model','PRIVATE_MODEL_A',NULL,0,'PRIVATE_TURN_RAW'),
          (1,2,2,'requested_model','PRIVATE_MODEL_B',NULL,1,'PRIVATE_TURN_RAW'),
          (1,2,3,'served_model_fallback','PRIVATE_MODEL_B','PRIVATE_SERVED_MODEL',0,'PRIVATE_TURN_RAW');
        INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,input_tokens,output_tokens,cached_input_tokens,reasoning_output_tokens,total_tokens,context_window,context_tokens,rate_limit_id,primary_used_percent,has_reset,has_missing,has_inconsistent,raw_json) VALUES
          (1,5,1,'2026-01-01T00:00:00Z',100,20,40,5,120,1000,500,'PRIVATE_SCOPE',75.0,1,1,1,'PRIVATE_USAGE_RAW'),
          (1,6,1,NULL,10,2,4,1,12,NULL,NULL,NULL,NULL,0,0,0,'PRIVATE_USAGE_RAW');
        INSERT INTO session_usage(session_id,input_tokens,output_tokens,cached_input_tokens,reasoning_output_tokens,total_tokens,snapshot_count,per_turn_observation_count,reset_count,duplicate_count,missing_count,inconsistent_count) VALUES(1,110,22,44,6,132,2,1,1,0,1,1);
        INSERT INTO tool_calls(id,session_id,sequence,timestamp,call_id,tool_name,arguments,status,raw_json,kind) VALUES
          (1,1,7,NULL,'PRIVATE_CALL','PRIVATE_TOOL','PRIVATE_ARGUMENT','failed','PRIVATE_TOOL_RAW','tool'),
          (2,1,9,NULL,'PRIVATE_UNKNOWN_CALL','PRIVATE_TOOL','PRIVATE_ARGUMENT','called','PRIVATE_TOOL_RAW','tool');
        INSERT INTO tool_results(session_id,source_sequence,sequence_known,timestamp,call_id,tool_call_id,output,outcome,raw_json) VALUES
          (1,8,1,NULL,'PRIVATE_CALL',1,'PRIVATE_OUTPUT','failed','PRIVATE_RESULT_RAW');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

fn write_live_rollout(path: &Path, with_result: bool) {
    let mut records = vec![
        serde_json::json!({"type":"session_meta","timestamp":"2026-01-01T00:00:00Z","payload":{"id":"live-session"}}),
        serde_json::json!({"type":"response_item","timestamp":"2026-01-01T00:00:01Z","payload":{"type":"message","role":"user","content":[{"text":"synthetic request"}]}}),
        serde_json::json!({"type":"response_item","timestamp":"2026-01-01T00:00:02Z","payload":{"type":"function_call","call_id":"live-call","name":"synthetic_tool","arguments":"{}"}}),
    ];
    if with_result {
        records.push(serde_json::json!({"type":"response_item","timestamp":"2026-01-01T00:00:03Z","payload":{"type":"function_call_output","call_id":"live-call","output":"synthetic result"}}));
    }
    std::fs::write(
        path,
        records
            .into_iter()
            .map(|record| record.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}

async fn live_app() -> (
    tempfile::TempDir,
    PathBuf,
    PathBuf,
    SqlitePool,
    Router,
    String,
) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("source/.codex");
    let active = home.join("sessions/live.jsonl");
    std::fs::create_dir_all(active.parent().unwrap()).unwrap();
    write_live_rollout(&active, false);
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    crate::ingest::ingest_data_root(&pool, &home).await.unwrap();
    let stable_id: String = sqlx::query_scalar("SELECT stable_id FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool.clone(), crate::auth::Credentials::load(&auth).unwrap());
    (dir, home, active, pool, app, stable_id)
}

async fn paginated_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        "
        INSERT INTO agents VALUES(1,'codex','Synthetic Codex');
        INSERT INTO hosts VALUES(1,'host name');
        INSERT INTO users VALUES(1,1,'user/name');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'synthetic');
        ",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut transaction = pool.begin().await.unwrap();
    for id in 1..=105_i64 {
        sqlx::query(
            "INSERT INTO sessions(id,instance_id,external_id,stable_id,title,started_at,model,status,cwd) \
             VALUES(?,1,?,?,?,'2026-01-01','model &/+','complete','/synthetic')",
        )
        .bind(id)
        .bind(format!("session-{id}"))
        .bind(format!("{id:03}"))
        .bind(format!("Session {id}"))
        .execute(&mut *transaction)
        .await
        .unwrap();
        sqlx::query("INSERT INTO messages(session_id,sequence,role,content) VALUES(?,0,'user',?)")
            .bind(id)
            .bind(format!("sharedterm bounded result {id}"))
            .execute(&mut *transaction)
            .await
            .unwrap();
    }
    transaction.commit().await.unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

async fn bounded_transcript_app() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        "
        INSERT INTO agents VALUES(1,'codex','Synthetic Codex');
        INSERT INTO hosts VALUES(1,'host');
        INSERT INTO users VALUES(1,1,'user');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,'synthetic');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,started_at,model,status,cwd)
          VALUES(1,1,'long-session','1','Long session','2026-01-01','model','complete','/synthetic');
        ",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut transaction = pool.begin().await.unwrap();
    for sequence in 0..=105_i64 {
        let role = if sequence == 0 {
            "developer"
        } else if sequence % 2 == 0 {
            "user"
        } else {
            "assistant"
        };
        let content = if sequence == 0 {
            format!("<skills_instructions>needle {}TAIL", "&".repeat(20_000))
        } else if sequence == 50 {
            "**message-50**".to_owned()
        } else {
            format!("message-{sequence}")
        };
        sqlx::query("INSERT INTO messages(session_id,sequence,role,content) VALUES(1,?,?,?)")
            .bind(sequence)
            .bind(role)
            .bind(content)
            .execute(&mut *transaction)
            .await
            .unwrap();
    }
    transaction.commit().await.unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    (dir, app)
}

async fn get(app: &Router, uri: &str) -> (StatusCode, String) {
    let response = authenticated_response(app, uri).await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(
        response
            .headers()
            .contains_key(header::CONTENT_SECURITY_POLICY)
    );
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
    let status = response.status();
    let body = String::from_utf8(
        to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    (status, body)
}

async fn authenticated_response(app: &Router, uri: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(
                    header::AUTHORIZATION,
                    format!("bAsIc {}", STANDARD.encode("synthetic:password")),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn generated_images_are_listed_and_served_from_the_authorized_codex_home() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("copied-home/.codex");
    let images = home.join("generated_images/synthetic-native");
    std::fs::create_dir_all(&images).unwrap();
    let bytes = b"synthetic png bytes";
    std::fs::write(images.join("exec-synthetic.png"), bytes).unwrap();
    std::fs::write(
        images.join("exec-unlinked.png"),
        b"unlinked generated image",
    )
    .unwrap();
    std::fs::write(images.join("private.txt"), b"must not be served").unwrap();

    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::query("INSERT INTO agents(id,kind,display_name) VALUES(1,'codex','Codex')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO hosts(id,name) VALUES(1,'host'); INSERT INTO users(id,host_id,os_user) VALUES(1,1,'user');")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(1,1,1,?)")
        .bind(home.to_string_lossy().as_ref())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessions(id,instance_id,external_id,stable_id,title) VALUES(1,1,'synthetic-native','synthetic-stable','Synthetic images')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages(session_id,sequence,role,content) VALUES(1,1,'assistant','[preview](outputs/example.png) ordinary conversation')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tool_calls(session_id,sequence,tool_name,arguments) VALUES(1,2,'exec',?)")
        .bind("Copy-Item -LiteralPath 'C:/Users/test/.codex/generated_images/synthetic-native/exec-synthetic.png' -Destination 'outputs/example.png'")
        .execute(&pool)
        .await
        .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());

    let (status, session) = get(&app, "/sessions/synthetic-stable").await;
    assert_eq!(status, StatusCode::OK);
    assert!(session.contains("/sessions/synthetic-stable/generated-images"));
    assert!(session.contains("ordinary conversation"));
    assert!(session.contains("class=\"generated-image-previews\""));
    assert!(session.contains("class=\"generated-image-thumbnail\""));
    assert!(session.contains("loading=\"lazy\""));
    let output = session.find("ordinary conversation</p>").unwrap();
    let previews = session.find("class=\"generated-image-previews\"").unwrap();
    let thumbnail = session.find("class=\"generated-image-thumbnail\"").unwrap();
    let named_link = session.find(">preview</a></figcaption>").unwrap();
    assert!(output < previews && previews < thumbnail && thumbnail < named_link);
    assert!(session.contains("Generated images from this session"));
    assert!(session.contains("exec-unlinked.png"));
    let unlinked = session
        .split("Generated images from this session")
        .nth(1)
        .unwrap();
    assert!(!unlinked.contains("exec-synthetic.png"));
    assert!(session.contains(
        ".generated-image-grid figure{display:flex;flex-direction:column;align-items:flex-start;width:fit-content;max-width:100%;margin:0}"
    ));
    assert!(!session.contains(
        ".generated-image-grid figure{margin:0;padding:10px;background:var(--panel);border:1px solid var(--line)"
    ));

    let (status, listing) = get(&app, "/sessions/synthetic-stable/generated-images").await;
    assert_eq!(status, StatusCode::OK);
    assert!(listing.contains("Open generated image 1"));
    assert!(listing.contains("exec-synthetic.png"));
    assert!(listing.contains("exec-unlinked.png"));
    assert!(listing.contains("alt=\"Generated image 1 preview\""));
    assert!(listing.contains("class=\"generated-image-thumbnail\""));
    assert!(!listing.contains("private.txt"));

    let response = authenticated_response(
        &app,
        "/sessions/synthetic-stable/generated-images/exec-synthetic.png",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(response.headers()[header::CONTENT_DISPOSITION], "inline");
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap().as_ref(),
        bytes
    );
    assert_eq!(
        authenticated_response(
            &app,
            "/sessions/synthetic-stable/generated-images/private.txt"
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn filters_query_real_rows_individually_together_and_with_literal_input() {
    let (_dir, app) = seeded_app().await;
    let (_, branded_html) = get(&app, "/sessions").await;
    assert!(branded_html.contains("href=\"/favicon.ico\""));
    assert!(branded_html.contains("href=\"/assets/favicon-32.png\""));
    assert!(branded_html.contains("class=\"site-brand\""));
    assert!(branded_html.contains("src=\"/assets/agent-lens-logo.png\""));
    for (query, expected) in [
        ("", vec![3, 2, 1]),
        ("?host=host-a", vec![3, 1]),
        ("?user=user-b", vec![2]),
        ("?model=model-b", vec![3, 2]),
        ("?status=complete", vec![1]),
        (
            "?host=host-a&user=user-a&model=model-b&status=unknown",
            vec![3],
        ),
        ("?host=host-a&user=user-b", vec![]),
        ("?host=&user=&model=&status=", vec![3, 2, 1]),
        ("?host=%27%20OR%201%3D1--", vec![]),
    ] {
        let (status, html) = get(&app, &format!("/sessions{query}")).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        assert_eq!(
            html.matches("<a href=\"/sessions/").count(),
            expected.len(),
            "{query}"
        );
        let mut previous = None;
        for id in expected {
            let position = html.find(&format!("href=\"/sessions/{id}\"")).unwrap();
            assert!(
                previous.is_none_or(|last| last < position),
                "newest first: {query}"
            );
            previous = Some(position);
        }
    }
    let (_, html) = get(&app, "/sessions?model=model-b").await;
    assert!(html.contains("<option value=\"model-b\" selected>model-b</option>"));
    assert_eq!(html.matches("<option value=\"model-b\"").count(), 1);
    assert!(
        html.contains("<option value=\"model-a\""),
        "options remain available outside current filter"
    );
    assert!(html.contains("<td>host-b</td><td>user-b</td>"));
}

#[tokio::test]
async fn cron_runs_without_output_are_hidden_by_default_and_can_be_requested() {
    let (_dir, app) = cron_filter_app().await;
    let (status, default) = get(&app, "/sessions").await;
    assert_eq!(status, StatusCode::OK);
    for visible in [
        "ordinary-session",
        "cron-with-output",
        "state-cron-with-output",
    ] {
        assert!(
            default.contains(&format!("/sessions/{visible}")),
            "{default}"
        );
    }
    for hidden in ["cron-without-output", "state-cron-without-output"] {
        assert!(
            !default.contains(&format!("/sessions/{hidden}")),
            "{default}"
        );
    }
    assert!(default.contains("<option value=\"\">Cron runs with output</option>"));

    assert!(
        !default.contains("onchange="),
        "inline change handlers are blocked by the response CSP"
    );
    assert!(default.contains("<script src=\"/assets/session-filters.js\" defer></script>"));
    assert!(default.contains("data-session-filters"));
    let (status, script) = get(&app, "/assets/session-filters.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(script.contains("requestSubmit()"));
    let (status, hidden) = get(&app, "/sessions?cron=hide").await;
    assert_eq!(status, StatusCode::OK);
    assert!(hidden.contains("/sessions/ordinary-session"));
    for cron in [
        "cron-with-output",
        "cron-without-output",
        "state-cron-with-output",
        "state-cron-without-output",
    ] {
        assert!(
            !hidden.contains(&format!("/sessions/{cron}")),
            "cron session must be hidden: {cron}"
        );
    }
    assert!(hidden.contains("<option value=\"hide\" selected>Hide all cron jobs</option>"));

    let (status, all) = get(&app, "/sessions?cron=all").await;
    assert_eq!(status, StatusCode::OK);
    for visible in [
        "ordinary-session",
        "cron-with-output",
        "cron-without-output",
        "state-cron-with-output",
        "state-cron-without-output",
    ] {
        assert!(all.contains(&format!("/sessions/{visible}")), "{all}");
    }
    assert!(all.contains("<option value=\"all\" selected>All cron runs</option>"));
    assert_eq!(
        get(&app, "/sessions?cron=invalid").await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, transcript) = get(&app, "/sessions/cron-without-output").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        transcript.contains("Script gate returned <code>wakeAgent=false</code> — agent skipped.")
    );
}

#[tokio::test]
async fn projects_dates_archives_and_agents_filter_rendered_sessions() {
    let (_dir, app) = navigation_app().await;
    let (status, all) = get(&app, "/sessions").await;
    assert_eq!(status, StatusCode::OK);
    assert!(all.contains("<td>Mono</td>"));
    assert!(all.contains("<td>Mono / API</td>"));
    assert!(all.contains("<td>Windows Repo / UI</td>"));
    assert!(all.contains("<option value=\"Mono / API\">Mono / API</option>"));
    assert!(all.contains("Missing metadata"));
    assert!(all.contains("Dates in UTC"));
    assert!(all.find("/sessions/session-z").unwrap() < all.find("/sessions/session-a").unwrap());
    assert!(all.find("/sessions/session-a").unwrap() < all.find("/sessions/session-two").unwrap());
    assert!(
        all.find("/sessions/session-a").unwrap() < all.find("/sessions/session-offset").unwrap(),
        "sorting must compare timestamp instants rather than raw offsets"
    );
    assert!(
        all.contains("2026-01-01T23:30:00Z"),
        "last activity must render"
    );

    for (query, expected, absent) in [
        ("?project=Mono", "session-one", "session-two"),
        ("?project=Mono%20%2F%20API", "session-two", "session-one"),
        ("?archive=archived", "session-two", "session-one"),
        (
            "?agent=other-agent&archive=active",
            "session-z",
            "session-one",
        ),
        (
            "?host=windows&project=Windows%20Repo%20%2F%20UI&agent=other-agent&archive=active",
            "session-z",
            "session-a",
        ),
        ("?q=UI", "session-z", "session-a"),
        ("?from=2026-01-02&to=2026-01-02", "session-two", "session-z"),
    ] {
        let (status, html) = get(&app, &format!("/sessions{query}")).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        assert!(
            html.contains(&format!("/sessions/{expected}")),
            "{query}: {html}"
        );
        assert!(
            !html.contains(&format!("/sessions/{absent}")),
            "{query}: {html}"
        );
    }
    let (_, local_boundary) = get(&app, "/sessions?from=2026-01-02&to=2026-01-02").await;
    assert!(
        !local_boundary.contains("/sessions/session-one"),
        "the default account preference uses UTC date boundaries"
    );
    assert!(!local_boundary.contains("Missing metadata"));

    let (_, empty) = get(&app, "/sessions?project=does-not-exist").await;
    assert!(empty.contains("No sessions match these filters."));
    for query in [
        "?from=2026-02-30",
        "?to=not-a-date",
        "?from=2026-02-02&to=2026-02-01",
    ] {
        assert_eq!(
            get(&app, &format!("/sessions{query}")).await.0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }

    let (status, transcript) = get(&app, "/sessions/session-z").await;
    assert_eq!(status, StatusCode::OK);
    assert!(transcript.contains("Windows Repo / UI"));
    assert!(transcript.contains("other-agent"));
    assert!(transcript.contains("active"));
}

#[tokio::test]
async fn usage_dashboard_uses_event_time_and_reconciles_grouped_detail() {
    let (_dir, pool, app) = usage_dashboard_app().await;
    let uri = "/usage?period=month&group=model&from=2026-02-01&to=2026-02-28";
    let (status, html) = get(&app, uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Historical usage"));
    assert!(html.contains("observed in UTC"));
    assert!(html.contains("<strong>50</strong>"));
    assert!(html.contains("<strong>10</strong><small>20.0%</small>"));
    assert!(html.contains("<strong>17</strong>"));
    assert!(html.contains("<strong>Unavailable</strong>"));
    assert!(html.contains("<strong>67</strong>"));
    assert!(html.contains("2 attributed observations across 2 sessions"));
    assert!(html.contains("1 observations have no usable timestamp"));
    assert!(html.contains("Unknown model"));
    assert!(html.contains("<td>0</td><td>0</td><td>Unavailable</td><td>7</td>"));
    assert!(html.contains("href=\"/sessions/usage-one\""));
    assert!(!html.contains("Hidden usage"));
    assert!(!html.contains("10,000"));

    let projects_path = _dir.path().join("projects.json");
    let projects = crate::projects::ProjectConfig::load(Some(&projects_path)).unwrap();
    let filters = UsageFilters {
        period: "month",
        group: "model",
        from: Some("2026-02-01"),
        to: Some("2026-02-28"),
    };
    let access = crate::auth::AccessScope::all();
    let totals = queries::usage_totals(&pool, &filters, &projects, &access)
        .await
        .unwrap();
    let detail = queries::usage_groups(&pool, &filters, &projects, &access, 0, USAGE_PAGE_SIZE)
        .await
        .unwrap();
    assert_eq!(
        (
            detail
                .iter()
                .filter_map(|row| row.input_tokens)
                .sum::<i64>(),
            detail
                .iter()
                .filter_map(|row| row.output_tokens)
                .sum::<i64>(),
            detail
                .iter()
                .filter_map(|row| row.cached_input_tokens)
                .sum::<i64>(),
            detail
                .iter()
                .filter_map(|row| row.reasoning_output_tokens)
                .sum::<i64>(),
            detail
                .iter()
                .filter_map(|row| row.total_tokens)
                .sum::<i64>(),
        ),
        (
            totals.input_tokens.unwrap(),
            totals.output_tokens.unwrap(),
            totals.cached_input_tokens.unwrap(),
            totals.reasoning_output_tokens.unwrap(),
            totals.total_tokens.unwrap(),
        ),
        "the complete grouped result must reconcile to the selected overview"
    );

    let (_, weekly) = get(&app, "/usage?period=week&group=session").await;
    assert!(weekly.contains("2026-01-26"));
    assert!(weekly.contains("2026-02-02"));
    assert!(weekly.contains("href=\"/sessions/usage-one\""));
    let (_, daily) = get(
        &app,
        "/usage?period=day&group=agent&from=2026-01-31&to=2026-01-31",
    )
    .await;
    assert!(daily.contains("<td>2026-01-31</td><td>codex</td>"));
    for (group, expected) in [
        ("project", "Fixture project"),
        ("host", "alpha"),
        ("user", "one"),
        ("agent", "codex"),
    ] {
        let (_, grouped) = get(
            &app,
            &format!("/usage?period=month&group={group}&from=2026-02-01&to=2026-02-28"),
        )
        .await;
        assert!(grouped.contains(expected), "group={group}: {grouped}");
        if group == "project" {
            assert!(grouped.contains("Unassigned project"));
        }
    }

    for uri in [
        "/usage?period=year",
        "/usage?group=invalid",
        "/usage?from=2026-02-30",
        "/usage?from=2026-03-01&to=2026-02-01",
        "/usage?page=0",
    ] {
        assert_eq!(get(&app, uri).await.0, StatusCode::BAD_REQUEST, "{uri}");
    }
}

#[tokio::test]
async fn usage_dashboard_bounds_rows_and_preserves_range_navigation() {
    let (_dir, pool, app) = usage_dashboard_app().await;
    let mut transaction = pool.begin().await.unwrap();
    for index in 0..=USAGE_PAGE_SIZE as i64 {
        let session_id = 100 + index;
        sqlx::query(
            "INSERT INTO sessions(id,instance_id,external_id,stable_id,title,model) VALUES(?,1,?,?,?,'model-page')",
        )
        .bind(session_id)
        .bind(format!("page-{index}"))
        .bind(format!("usage-page-{index}"))
        .bind(format!("Usage page {index}"))
        .execute(&mut *transaction)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,delta_input_tokens,delta_output_tokens,delta_cached_input_tokens,delta_total_tokens,cumulative_present) VALUES(?,1,1,'2026-02-10T12:00:00Z',?,?,?, ?,1)",
        )
        .bind(session_id)
        .bind(index + 1)
        .bind(index + 1)
        .bind(0_i64)
        .bind((index + 1) * 2)
        .execute(&mut *transaction)
        .await
        .unwrap();
    }
    transaction.commit().await.unwrap();

    let query = "period=day&group=session&from=2026-02-10&to=2026-02-10";
    let (status, first) = get(&app, &format!("/usage?{query}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        first.len() < 256 * 1024,
        "usage page was {} bytes",
        first.len()
    );
    assert!(first.contains(
        "rel=\"next\" href=\"/usage?period=day&#38;group=session&#38;from=2026-02-10&#38;to=2026-02-10&#38;page=2\""
    ));
    let (_, second) = get(&app, &format!("/usage?{query}&page=2")).await;
    assert!(second.contains("rel=\"prev\""));
    assert!(second.contains("rel=\"next\""));
    let (_, third) = get(&app, &format!("/usage?{query}&page=3")).await;
    assert!(third.contains("rel=\"prev\""));
    assert!(!third.contains("rel=\"next\""));
}

#[tokio::test]
async fn turn_history_renders_models_durations_tool_outcomes_and_evidence_links() {
    let (_dir, _pool, app) = turn_history_app().await;
    let (status, html) = get(&app, "/sessions/turn-history/turns").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Turn and model history"));
    assert!(html.contains("Turn 1 · complete"));
    assert!(html.contains("Duration 1m 2s"));
    assert!(html.contains("Requested: <a href="));
    assert!(html.contains(">requested-a2</a>"));
    assert!(html.contains("Observed served fallback: <a href="));
    assert!(html.contains(">served-b</a>"));
    assert!(
        html.contains("Tools: 2 requested · 2 results observed · 1 failed · 0 outcome unknown")
    );
    assert!(
        html.contains("Tools: 1 requested · 0 results observed · 0 failed · 1 outcome unknown")
    );
    assert!(html.contains("Turn 2 · interrupted <span class=\"timeline-state\">resumed</span>"));
    assert!(html.matches("Duration Unavailable").count() >= 3);
    assert!(html.contains("Turn 3 · unclosed"));
    assert!(html.contains("Terminal evidence unavailable"));
    assert!(html.contains("Opening evidence unavailable"));
    assert_eq!(html.matches(">Opening evidence</a>").count(), 3);
    assert_eq!(html.matches(">Terminal evidence</a>").count(), 3);
    assert!(html.contains("event-2-turns"));
    assert!(html.contains("event-9-turns"));

    let (status, timeline) = get(&app, "/sessions/turn-history?event=turns").await;
    assert_eq!(status, StatusCode::OK);
    for evidence in [
        "Requested model",
        "Requested model changed",
        "Observed served-model fallback",
        "Turn completed",
        "Turn interrupted",
        "Turn resumed",
    ] {
        assert!(timeline.contains(evidence), "{evidence}: {timeline}");
    }
    assert!(timeline.find("Requested model").unwrap() < timeline.find("Turn completed").unwrap());
    assert!(timeline.contains("Requested model: requested-a"));
    assert!(timeline.contains("Observed served model: served-b"));
    assert!(timeline.contains("Turn turn-one"));
    assert!(!timeline.contains("Tool request:"));
    assert!(!timeline.contains("Synthetic turn history</strong>"));

    assert_eq!(
        get(&app, "/sessions/turn-history/turns?page=0").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        get(&app, "/sessions/missing/turns").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn turn_history_is_bounded_and_paginated() {
    let (_dir, pool, app) = turn_history_app().await;
    let mut transaction = pool.begin().await.unwrap();
    for ordinal in 5..=55_i64 {
        sqlx::query("INSERT INTO turns(session_id,ordinal,start_kind,outcome) VALUES(1,?,'unknown','unclosed')")
            .bind(ordinal)
            .execute(&mut *transaction)
            .await
            .unwrap();
    }
    transaction.commit().await.unwrap();
    let (status, first) = get(&app, "/sessions/turn-history/turns").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first.matches("<article class=\"message turn\"").count(), 50);
    assert!(first.len() < 192 * 1024);
    assert!(first.contains("rel=\"next\" href=\"/sessions/turn-history/turns?page=2\""));
    let (_, second) = get(&app, "/sessions/turn-history/turns?page=2").await;
    assert_eq!(second.matches("<article class=\"message turn\"").count(), 5);
    assert!(second.contains("rel=\"prev\""));
    assert!(!second.contains("rel=\"next\""));
}

#[tokio::test]
async fn diagnostics_render_freshness_scope_summaries_and_evidence_links() {
    let (_dir, _pool, app) = diagnostics_app().await;
    let (status, html) = get(&app, "/diagnostics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Observed pressure and diagnostics"));
    assert!(html.contains("not live subscription allowances or task-quality scores"));
    for (label, count) in [
        ("Interrupted turns", 1),
        ("Incomplete turns", 1),
        ("Accounting anomalies", 2),
        ("Observed tool failures", 1),
    ] {
        assert!(
            html.contains(&format!("{label}</span><strong>{count}</strong>")),
            "{label}: {html}"
        );
    }
    assert!(html.contains("60,000 / 100,000 (60.0%)"));
    assert!(html.contains("88.0% used · 300 minute window"));
    assert!(html.contains("reported reset in 60s"));
    assert!(html.contains("expired observation"));
    assert!(html.contains("stale observation"));
    assert!(html.contains("recent observation"));
    assert!(html.contains("inconsistent observation"));
    assert!(html.contains("synthetic-scope"));
    assert!(html.contains("recent-scope"));
    assert!(html.contains("synthetic-host"));
    assert!(html.contains("synthetic-user"));
    assert!(!html.contains("hidden-scope"));
    assert!(!html.contains("999,999"));
    assert!(html.contains("Diagnostics &#60;safe&#62;"));
    assert!(html.contains("event-2-turns"));
    assert!(html.contains("/sessions/diagnostics/turns?page=1#turn-2"));
    assert!(html.contains("event-3-diagnostics"));
    assert!(html.contains("event-6-result"));

    let (status, evidence) = get(&app, "/sessions/diagnostics?event=diagnostics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(evidence.contains("Context and rate observation"));
    assert!(evidence.contains("Accounting flags: inconsistent"));
    assert!(evidence.contains("Accounting flags: missing"));
    assert!(
        evidence.find("event-3-diagnostics").unwrap()
            < evidence.find("event-4-diagnostics").unwrap()
    );
}

#[tokio::test]
async fn diagnostics_bound_snapshot_and_evidence_queries() {
    let (_dir, pool, app) = diagnostics_app().await;
    let mut transaction = pool.begin().await.unwrap();
    for index in 0..55_i64 {
        sqlx::query("INSERT INTO usage_events(session_id,source_sequence,sequence_known,timestamp,context_window,context_tokens,raw_json) VALUES(1,?,1,datetime('now'),100000,?, '{}')")
            .bind(100 + index)
            .bind(index)
            .execute(&mut *transaction)
            .await
            .unwrap();
    }
    for ordinal in 10..35_i64 {
        sqlx::query("INSERT INTO turns(session_id,ordinal,start_kind,end_sequence,outcome) VALUES(1,?,'unknown',?,'interrupted')")
            .bind(ordinal)
            .bind(200 + ordinal)
            .execute(&mut *transaction)
            .await
            .unwrap();
    }
    transaction.commit().await.unwrap();

    let access = crate::auth::AccessScope::all();
    assert_eq!(
        queries::pressure_snapshots(&pool, &access)
            .await
            .unwrap()
            .len(),
        50
    );
    assert_eq!(
        queries::diagnostic_evidence(&pool, "interruption", &access)
            .await
            .unwrap()
            .len(),
        20
    );
    let (status, html) = get(&app, "/diagnostics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.len() < 256 * 1024,
        "diagnostics page was {} bytes",
        html.len()
    );
}

#[tokio::test]
async fn postmortem_exports_are_deterministic_aggregate_only_and_redacted() {
    let (_dir, app) = postmortem_app().await;
    let json_response = authenticated_response(&app, "/sessions/postmortem/postmortem/json").await;
    assert_eq!(json_response.status(), StatusCode::OK);
    assert_eq!(
        json_response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    assert_eq!(
        json_response.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"agent-lens-postmortem.json\""
    );
    assert_eq!(json_response.headers()[header::CACHE_CONTROL], "no-store");
    let json = String::from_utf8(
        to_bytes(json_response.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["format_version"], 1);
    assert_eq!(value["redaction"]["profile"], "aggregate-only");
    assert_eq!(value["session"]["stable_id"], "postmortem");
    assert_eq!(value["session"]["agent_kind"], "other");
    assert_eq!(value["turns"]["completed"], 1);
    assert_eq!(value["turns"]["interrupted"], 1);
    assert_eq!(value["turns"]["unclosed"], 1);
    assert_eq!(value["turns"]["terminal_only"], 1);
    assert_eq!(value["usage"]["reported_total_tokens"], 132);
    assert_eq!(value["models"]["requested_model_changes"], 1);
    assert_eq!(value["models"]["observed_served_model_fallbacks"], 1);
    assert_eq!(value["tools"]["failures_observed"], 1);
    assert_eq!(value["tools"]["outcomes_unknown"], 1);
    assert_eq!(value["pressure"]["context_observations"], 1);
    assert_eq!(value["pressure"]["rate_limit_observations"], 1);
    assert_eq!(value["reason_codes"].as_array().unwrap().len(), 14);

    let (session_status, session_html) = get(&app, "/sessions/postmortem").await;
    assert_eq!(session_status, StatusCode::OK);
    assert!(session_html.contains("href=\"/sessions/postmortem/postmortem/json\""));
    assert!(session_html.contains("href=\"/sessions/postmortem/postmortem/md\""));

    let second_json = get(&app, "/sessions/postmortem/postmortem/json").await.1;
    assert_eq!(json, second_json, "exports must be deterministic");

    let markdown_response =
        authenticated_response(&app, "/sessions/postmortem/postmortem/md").await;
    assert_eq!(markdown_response.status(), StatusCode::OK);
    assert_eq!(
        markdown_response.headers()[header::CONTENT_TYPE],
        "text/markdown; charset=utf-8"
    );
    assert_eq!(
        markdown_response.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"agent-lens-postmortem.md\""
    );
    let markdown = String::from_utf8(
        to_bytes(markdown_response.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(markdown.contains("# Redacted AgentLens postmortem"));
    assert!(markdown.contains("`turn_interrupted` (1)"));
    assert!(markdown.contains("this does not establish task failure"));
    assert!(markdown.contains("## Excluded by redaction"));

    for private in [
        "PRIVATE_",
        "PRIVATE_PROMPT",
        "PRIVATE_CODE",
        "PRIVATE_ARGUMENT",
        "PRIVATE_OUTPUT",
        "PRIVATE_PATH",
        "PRIVATE_HOST",
        "PRIVATE_USER",
        "PRIVATE_MODEL",
        "PRIVATE_CREDENTIAL",
    ] {
        assert!(!json.contains(private), "JSON disclosed {private}: {json}");
        assert!(
            !markdown.contains(private),
            "Markdown disclosed {private}: {markdown}"
        );
    }

    assert_eq!(
        get(&app, "/sessions/postmortem/postmortem/xml").await.0,
        StatusCode::NOT_FOUND
    );
    let (_, _, hidden_app) = diagnostics_app().await;
    assert_eq!(
        get(&hidden_app, "/sessions/hidden-diagnostics/postmortem/json")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn live_reader_observes_committed_bounded_replacements_and_archive_moves() {
    let (_dir, home, active, pool, app, stable_id) = live_app().await;
    let page_uri = format!("/sessions/{stable_id}?section=1&event=tools");
    let (status, initial_html) = get(&app, &page_uri).await;
    assert_eq!(status, StatusCode::OK);
    for expected in [
        "data-live-reader",
        "data-live-toggle",
        "data-live-content",
        "class=\"timeline-anchor\"",
        "Last successful import:",
        "Source observed:",
        "Source projection:",
        "value=\"tools\" selected",
        "src=\"/assets/live-reader.js\"",
    ] {
        assert!(initial_html.contains(expected), "missing {expected}");
    }
    assert!(initial_html.len() < 128 * 1024);

    let status_uri = format!("/sessions/{stable_id}/live-status");
    let (status, initial_json) = get(&app, &status_uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(initial_json.len() < 1024);
    let initial: serde_json::Value = serde_json::from_str(&initial_json).unwrap();
    assert_eq!(initial["connection"], "connected");
    assert_eq!(initial["source_state"], "recent");
    assert_eq!(initial["source_projection_status"], "ok");
    assert!(initial["last_successful_import"].is_string());
    assert!(initial["source_observed_at"].is_string());

    sqlx::query("UPDATE source_files SET observed_at=datetime('now','-10 minutes')")
        .execute(&pool)
        .await
        .unwrap();
    let stale: serde_json::Value = serde_json::from_str(&get(&app, &status_uri).await.1).unwrap();
    assert_eq!(stale["source_state"], "stale");

    write_live_rollout(&active, true);
    let refresh = crate::ingest::ingest_data_root(&pool, &home);
    let readers = async {
        for _ in 0..12 {
            let (status, html) = get(&app, &page_uri).await;
            assert_eq!(status, StatusCode::OK);
            assert!(html.contains("Tool request: synthetic_tool"));
            if html.contains("Tool result: synthetic_tool") {
                assert!(html.contains("requested · output observed"));
            }
            assert!(html.len() < 128 * 1024);
        }
    };
    let (refresh, ()) = tokio::join!(refresh, readers);
    assert_eq!(refresh.unwrap().sessions, 1);
    let (status, updated_html) = get(&app, &page_uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(updated_html.contains("Tool result: synthetic_tool"));
    assert!(updated_html.contains("requested · output observed"));
    let updated: serde_json::Value = serde_json::from_str(&get(&app, &status_uri).await.1).unwrap();
    assert!(updated["revision"].as_i64() > initial["revision"].as_i64());
    assert_eq!(updated["source_state"], "recent");

    let archived = home.join("archived_sessions/live.jsonl");
    std::fs::create_dir_all(archived.parent().unwrap()).unwrap();
    std::fs::rename(&active, &archived).unwrap();
    let moved = crate::ingest::ingest_data_root(&pool, &home).await.unwrap();
    assert_eq!((moved.sessions, moved.removed_files), (1, 1));
    let (status, archived_html) = get(&app, &page_uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(archived_html.contains("<span>archived</span>"));
    assert!(archived_html.contains("Tool result: synthetic_tool"));

    let (status, script) = get(&app, "/assets/live-reader.js").await;
    assert_eq!(status, StatusCode::OK);
    for behavior in [
        "window.location.href",
        "details.message",
        "openStates",
        "window.scrollBy",
        "sessionStorage",
        "disconnected",
        "schedule(RETRY_MS)",
    ] {
        assert!(
            script.contains(behavior),
            "client behavior missing {behavior}"
        );
    }
    assert!(script.len() < 16 * 1024);
}

#[tokio::test]
async fn sessions_are_paginated_with_stable_order_and_filter_navigation() {
    let (_dir, app) = paginated_app().await;

    let (status, first) = get(&app, "/sessions").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first.matches("<a href=\"/sessions/").count(), 50);
    assert!(
        first.len() < 64 * 1024,
        "response was {} bytes",
        first.len()
    );
    assert_session_order(&first, (56..=105).rev());
    assert!(!first.contains("href=\"/sessions/055\""));
    assert!(!first.contains("rel=\"prev\""));
    assert!(first.contains("rel=\"next\" href=\"/sessions?page=2\""));
    assert!(first.contains("Page 1"));

    let encoded_filter = "host=host%20name&user=user%2Fname&model=model%20%26%2F%2B&agent=codex&archive=unknown&from=2026-01-01&to=2026-01-01";
    let escaped_filter = encoded_filter.replace('&', "&#38;");
    let (status, second) = get(&app, &format!("/sessions?{encoded_filter}&page=2")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second.matches("<a href=\"/sessions/").count(), 50);
    assert_session_order(&second, (6..=55).rev());
    assert!(
        second.contains(&format!(
            "rel=\"prev\" href=\"/sessions?{escaped_filter}&#38;page=1\""
        )),
        "{second}"
    );
    assert!(second.contains(&format!(
        "rel=\"next\" href=\"/sessions?{escaped_filter}&#38;page=3\""
    )));
    assert!(second.contains("<option value=\"model &#38;/+\" selected>"));
    assert!(second.contains("Page 2"));

    let (status, third) = get(&app, &format!("/sessions?{encoded_filter}&page=3")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(third.matches("<a href=\"/sessions/").count(), 5);
    assert_session_order(&third, (1..=5).rev());
    assert!(third.contains("rel=\"prev\""));
    assert!(!third.contains("rel=\"next\""));
    assert!(third.contains("Page 3"));

    for page in ["0", "100001", "not-a-number"] {
        assert_eq!(
            get(&app, &format!("/sessions?page={page}")).await.0,
            StatusCode::BAD_REQUEST,
            "page={page}"
        );
    }
}

#[tokio::test]
async fn search_is_safe_composable_and_links_to_an_ordinary_matching_message() {
    let (_dir, app) = seeded_app().await;

    for (query, expected, absent) in [
        ("Session%20B", "/sessions/2", "/sessions/1"),
        ("session-c", "/sessions/3", "/sessions/2"),
        ("ordinarymatch", "/sessions/1", "/sessions/2"),
    ] {
        let (status, html) = get(&app, &format!("/sessions?q={query}")).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        assert!(html.contains(expected), "{query}: {html}");
        assert!(!html.contains(absent), "{query}: {html}");
    }

    let (_, ordinary) = get(&app, "/sessions?q=ordinarymatch").await;
    assert!(
        ordinary.contains("href=\"/sessions/1/messages/1\""),
        "{ordinary}"
    );
    assert!(
        !ordinary.contains("/messages/0"),
        "setup match obscured conversation"
    );

    let (_, unsafe_html) = get(&app, "/sessions?q=needle").await;
    let normalized = unsafe_html
        .replace("&#60;", "&lt;")
        .replace("&#62;", "&gt;")
        .replace("&#38;", "&amp;");
    assert!(normalized.contains("&lt;script&gt;<mark>needle</mark> &amp; unsafe"));
    assert!(!unsafe_html.contains("<script>"));
    assert!(unsafe_html.contains("href=\"/sessions/1/messages/4\""));

    let (_, combined) = get(&app, "/sessions?q=ordinarymatch&status=complete").await;
    assert!(combined.contains("/sessions/1"));
    let (_, excluded) = get(&app, "/sessions?q=ordinarymatch&status=aborted").await;
    assert!(excluded.contains("No sessions match these filters."));

    for query in ["%22", "%27%20OR%201%3D1--", "foo-bar%2Fbaz", "%E2%9C%93"] {
        assert_eq!(
            get(&app, &format!("/sessions?q={query}")).await.0,
            StatusCode::OK,
            "special query {query}"
        );
    }
    let long_query = "x".repeat(crate::search::MAX_QUERY_CHARS + 1);
    assert_eq!(
        get(&app, &format!("/sessions?q={long_query}")).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn transcript_search_large_results_keep_page_and_response_bounded() {
    let (_dir, app) = paginated_app().await;
    let (_, first) = get(&app, "/sessions?q=sharedterm").await;
    assert_eq!(first.matches("class=\"search-preview\"").count(), 50);
    assert!(
        first.len() < 96 * 1024,
        "response was {} bytes",
        first.len()
    );
    assert!(first.contains("rel=\"next\" href=\"/sessions?q=sharedterm&#38;page=2\""));

    let (_, second) = get(&app, "/sessions?q=sharedterm&page=2").await;
    assert_eq!(second.matches("class=\"search-preview\"").count(), 50);
    assert!(second.contains("rel=\"prev\" href=\"/sessions?q=sharedterm&#38;page=1\""));
    assert!(second.contains("rel=\"next\" href=\"/sessions?q=sharedterm&#38;page=3\""));
}

fn assert_session_order(html: &str, expected: impl IntoIterator<Item = i64>) {
    let mut previous = None;
    for id in expected {
        let position = html
            .find(&format!("href=\"/sessions/{id:03}\""))
            .unwrap_or_else(|| panic!("missing session {id}"));
        assert!(
            previous.is_none_or(|last| last < position),
            "session {id} was out of order"
        );
        previous = Some(position);
    }
}

#[tokio::test]
async fn long_transcripts_use_bounded_sections_and_lazy_message_parts() {
    let (_dir, app) = bounded_transcript_app().await;
    let (_, search) = get(&app, "/sessions?q=needle").await;
    assert!(
        search.len() < 64 * 1024,
        "search response was {} bytes",
        search.len()
    );

    let (status, first) = get(&app, "/sessions/1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first.matches("<details class=\"message").count(), 50);
    assert!(
        first.len() < 128 * 1024,
        "response was {} bytes",
        first.len()
    );
    assert!(first.contains("message-49"));
    assert!(!first.contains("message-50"));
    assert!(!first.contains("TAIL"));
    assert!(first.contains(
        "<details class=\"message developer\"><summary><strong>Available skills</strong>"
    ));
    assert!(first.contains("href=\"/sessions/1/messages/0\""));
    assert!(first.contains("rel=\"next\" href=\"/sessions/1?section=2\""));
    assert!(!first.contains("rel=\"prev\""));

    let (status, second) = get(&app, "/sessions/1?section=2").await;
    assert_eq!(status, StatusCode::OK);
    assert!(second.find("message-50").unwrap() < second.find("message-99").unwrap());
    assert!(second.contains("<strong>message-50</strong>"));
    assert!(!second.contains("message-100"));
    assert!(second.contains("rel=\"prev\" href=\"/sessions/1?section=1\""));
    assert!(second.contains("rel=\"next\" href=\"/sessions/1?section=3\""));

    let (status, third) = get(&app, "/sessions/1?section=3").await;
    assert_eq!(status, StatusCode::OK);
    assert!(third.find("message-100").unwrap() < third.find("message-105").unwrap());
    assert!(!third.contains("rel=\"next\""));

    let (status, part_one) = get(&app, "/sessions/1/messages/0").await;
    assert_eq!(status, StatusCode::OK);
    assert!(part_one.len() < 128 * 1024);
    assert!(!part_one.contains("TAIL"));
    assert!(part_one.contains("rel=\"next\" href=\"/sessions/1/messages/0?part=2\""));
    assert!(part_one.contains("href=\"/sessions/1?section=1#event-0-message\""));

    let (status, part_two) = get(&app, "/sessions/1/messages/0?part=2").await;
    assert_eq!(status, StatusCode::OK);
    assert!(part_two.len() < 128 * 1024);
    assert!(part_two.contains("TAIL"));
    assert!(part_two.contains("rel=\"prev\""));
    assert!(!part_two.contains("rel=\"next\""));

    for path in [
        "/sessions/1?section=0",
        "/sessions/1?section=100001",
        "/sessions/1?section=invalid",
        "/sessions/1/messages/0?part=0",
        "/sessions/1/messages/0?part=3",
        "/sessions/1/messages/0?part=invalid",
    ] {
        assert_eq!(get(&app, path).await.0, StatusCode::BAD_REQUEST, "{path}");
    }
    assert_eq!(
        get(&app, "/sessions/1/messages/999").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn transcript_route_orders_groups_collapses_and_escapes_stored_messages() {
    let (_dir, app) = seeded_app().await;
    let (status, html) = get(&app, "/sessions/1").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<h1>Session A</h1>"));
    assert_eq!(html.matches("<details class=\"message").count(), 4);
    assert_eq!(html.matches(" open>").count(), 3);
    assert!(html.contains(
        "<details class=\"message developer\"><summary><strong>Multi-agent role</strong>"
    ));
    assert_eq!(html.matches("<strong>assistant</strong>").count(), 1);
    assert!(html.find("first reply").unwrap() < html.find("second reply").unwrap());
    assert!(html.find("synthetic request").unwrap() < html.find("first reply").unwrap());
    let normalized = html
        .replace("&#60;", "&lt;")
        .replace("&#62;", "&gt;")
        .replace("&#47;", "/")
        .replace("&#38;", "&amp;");
    assert!(
        normalized.contains("&lt;script&gt;needle &amp; unsafe&lt;/script&gt;"),
        "synthetic HTML: {html}"
    );
    assert!(!html.contains("<script>"));
    assert!(html.contains("<strong>bold</strong>"));
    assert!(html.contains("<table>"));
    assert!(html.contains("<code class=\"language-rust\">fn demo() {}"));
    assert_eq!(
        html.matches("<img").count(),
        1,
        "only the brand image renders"
    );
    assert!(!html.contains("example.invalid/pixel.png"));
    assert!(!html.contains("href=\"javascript:"));
    let (_, message_html) = get(&app, "/sessions/1/messages/4").await;
    assert!(message_html.contains("<strong>bold</strong>"));
    assert!(message_html.contains("<table>"));
    assert_eq!(
        message_html.matches("<img").count(),
        1,
        "only the brand image renders"
    );
    assert!(!message_html.contains("example.invalid/pixel.png"));
    assert!(!message_html.contains("href=\"javascript:"));
    for path in ["/sessions/1", "/sessions/1/messages/3"] {
        let (status, rendered) = get(&app, path).await;
        assert_eq!(status, StatusCode::OK);
        assert!(rendered.contains("access file"));
        assert!(rendered.contains("Compose stack"));
        assert!(!rendered.contains("href=\"/srv/synthetic/"), "{path}");
        assert!(
            rendered.contains("href=\"https://example.invalid/setup\""),
            "{path}"
        );
    }
    assert_eq!(get(&app, "/sessions/999").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&app, "/sessions/invalid").await.0,
        StatusCode::NOT_FOUND
    );
    let (status, html) = get(&app, "/sessions/2").await;
    assert_eq!(status, StatusCode::OK);
    assert!(!html.contains("<details"));
}

#[tokio::test]
async fn tool_timeline_interleaves_filters_anchors_states_and_lazy_details() {
    let (_dir, app) = tool_timeline_app().await;
    let (status, html) = get(&app, "/sessions/timeline").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(html.matches("<details class=\"message").count(), 12);
    assert!(
        html.len() < 128 * 1024,
        "timeline response was {} bytes",
        html.len()
    );
    let ordered = [
        "initial ordinary conversation",
        "Tool request: shell",
        "plain result",
        "<strong>Question</strong>",
        "<strong>Answer</strong>",
        "Tool request: runner",
        "failed safely",
        "question without answer",
        "Orphan tool result",
        "resumed ordinary conversation",
    ];
    let mut last = 0;
    for value in ordered {
        let position = html
            .find(value)
            .unwrap_or_else(|| panic!("missing {value}"));
        assert!(position >= last, "{value} was out of source order");
        last = position;
    }
    assert!(html.contains("requested · output observed"));
    assert!(html.contains("requested · failed"));
    assert!(html.contains("requested · outcome unknown"));
    assert!(html.contains("id=\"event-3-tools\""));
    assert!(html.contains("id=\"event-4-results\""));
    assert!(html.contains("id=\"event-8-results\""));
    assert!(html.contains("Call question"));
    assert!(html.contains("&lt;unsafe&gt; {not json"));
    assert!(!html.contains("<unsafe>"));
    assert_eq!(html.matches("class=\"message user-input\" open").count(), 3);
    assert!(html.contains("href=\"/sessions/timeline/tools/10\""));
    assert!(html.contains("href=\"/sessions/timeline/results/11\""));
    assert!(!html.contains("ARGUMENT_TAIL"));
    assert!(!html.contains("OUTPUT_TAIL"));

    let (_, messages) = get(&app, "/sessions/timeline?event=messages").await;
    assert_eq!(messages.matches("<details class=\"message").count(), 2);
    assert!(!messages.contains("Tool request:"));
    let (_, tools) = get(&app, "/sessions/timeline?event=tools").await;
    assert_eq!(tools.matches("<details class=\"message").count(), 7);
    assert!(!tools.contains("<strong>Question</strong>"));
    assert!(!tools.contains("initial ordinary conversation"));
    let (_, questions) = get(&app, "/sessions/timeline?event=questions").await;
    assert_eq!(questions.matches("<details class=\"message").count(), 3);
    assert!(questions.contains("<strong>Question</strong>"));
    assert!(questions.contains("<strong>Answer</strong>"));
    assert!(!questions.contains("Tool request: shell"));
    assert_eq!(
        get(&app, "/sessions/timeline?event=invalid").await.0,
        StatusCode::BAD_REQUEST
    );

    let (_, call_one) = get(&app, "/sessions/timeline/tools/10").await;
    assert!(call_one.len() < 128 * 1024);
    assert!(!call_one.contains("ARGUMENT_TAIL"));
    assert!(call_one.contains("rel=\"next\" href=\"/sessions/timeline/tools/10?part=2\""));
    assert!(call_one.contains("href=\"/sessions/timeline?section=1#event-10-tools\""));
    let (_, call_two) = get(&app, "/sessions/timeline/tools/10?part=2").await;
    assert!(call_two.contains("ARGUMENT_TAIL"));
    assert!(!call_two.contains("rel=\"next\""));

    let (_, result_one) = get(&app, "/sessions/timeline/results/11").await;
    assert!(!result_one.contains("OUTPUT_TAIL"));
    assert!(result_one.contains("rel=\"next\" href=\"/sessions/timeline/results/11?part=2\""));
    let (_, result_two) = get(&app, "/sessions/timeline/results/11?part=2").await;
    assert!(result_two.contains("OUTPUT_TAIL"));
    for path in [
        "/sessions/timeline/tools/10?part=0",
        "/sessions/timeline/tools/10?part=3",
        "/sessions/timeline/results/99",
        "/sessions/other/tools/10",
    ] {
        let expected = if path.contains("part=0") || path.contains("part=3") {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::NOT_FOUND
        };
        assert_eq!(get(&app, path).await.0, expected, "{path}");
    }
}

#[tokio::test]
async fn tool_timeline_pages_and_previews_have_measured_bounds() {
    let (_dir, app) = bounded_tool_timeline_app().await;
    let (status, first) = get(&app, "/sessions/bounded-tools?event=tools").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first.matches("<details class=\"message").count(), 50);
    assert!(
        first.len() < 160 * 1024,
        "first timeline page was {} bytes",
        first.len()
    );
    assert!(first.contains("request-0-"));
    assert!(first.contains("result-24-"));
    assert!(!first.contains("request-25-"));
    assert!(first.contains("section=2&#38;event=tools"));

    let (status, second) = get(&app, "/sessions/bounded-tools?section=2&event=tools").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second.matches("<details class=\"message").count(), 10);
    assert!(
        second.len() < 48 * 1024,
        "second timeline page was {} bytes",
        second.len()
    );
    assert!(second.contains("request-25-"));
    assert!(second.contains("result-29-"));
    assert!(!second.contains("request-24-"));
    assert!(second.contains("section=1&#38;event=tools"));
}

#[tokio::test]
async fn direct_codex_home_omits_host_and_user_from_lists_and_transcripts() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("single/.codex/sessions");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("direct.jsonl"),
        include_bytes!("../../tests/fixtures/codex/rollout.jsonl"),
    )
    .unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    crate::ingest::ingest_data_root(&pool, &dir.path().join("single/.codex"))
        .await
        .unwrap();
    let id: String = sqlx::query_scalar("SELECT stable_id FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());

    let (_, list) = get(&app, "/sessions?host=ignored&user=ignored").await;
    assert!(!list.contains("aria-label=\"Host\""), "{list}");
    assert!(!list.contains("aria-label=\"User\""), "{list}");
    assert!(!list.contains("<th>Host</th>"), "{list}");
    assert!(!list.contains("<th>User</th>"), "{list}");
    assert!(list.contains(&format!("href=\"/sessions/{id}\"")), "{list}");
    let (_, transcript) = get(&app, &format!("/sessions/{id}")).await;
    assert!(!transcript.contains("<span> / </span>"), "{transcript}");
    let (_, usage) = get(&app, "/usage?group=host").await;
    assert!(!usage.contains("<option value=\"host\""), "{usage}");
    assert!(!usage.contains("<option value=\"user\""), "{usage}");
    assert!(
        usage.contains("<option value=\"session\" selected>session</option>"),
        "{usage}"
    );
    let (_, diagnostics) = get(&app, "/diagnostics").await;
    assert!(!diagnostics.contains("<th>Host</th>"), "{diagnostics}");
    assert!(!diagnostics.contains("<th>User</th>"), "{diagnostics}");
    assert_eq!(
        get(&app, "/sessions/1").await.0,
        StatusCode::NOT_FOUND,
        "rebuildable SQLite row IDs must not be public routes"
    );
}

#[tokio::test]
async fn codex_and_gemini_render_together_with_adapter_specific_messages() {
    let dir = tempfile::tempdir().unwrap();
    let codex = dir
        .path()
        .join("sources/synthetic-host/synthetic-user/.codex/sessions");
    let gemini = dir
        .path()
        .join("sources/synthetic-host/synthetic-user/.gemini/tmp/project/chats");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::create_dir_all(&gemini).unwrap();
    std::fs::write(
        codex.join("codex.jsonl"),
        include_bytes!("../../tests/fixtures/codex/rollout.jsonl"),
    )
    .unwrap();
    std::fs::write(
        gemini.join("session.jsonl"),
        include_str!("../../tests/fixtures/gemini/session.jsonl")
            .replace("/synthetic/project", "/workspace/gemini"),
    )
    .unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    crate::ingest::ingest_data_root(&pool, &dir.path().join("sources"))
        .await
        .unwrap();
    let gemini_id: String = sqlx::query_scalar(
        "SELECT s.stable_id FROM sessions s JOIN agent_instances i ON i.id=s.instance_id JOIN agents a ON a.id=i.agent_id WHERE a.kind='gemini'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let project_file = dir.path().join("projects.json");
    std::fs::write(
        &project_file,
        r#"{"timezone":"UTC","projects":[{"name":"Shared","host":"synthetic-host","root":"/workspace"}]}"#,
    )
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router_with_projects(
        pool,
        crate::auth::Credentials::load(&auth).unwrap(),
        crate::projects::ProjectConfig::load(Some(&project_file)).unwrap(),
    );

    let (status, list) = get(&app, "/sessions?project=Shared").await;
    assert_eq!(status, StatusCode::OK);
    assert!(list.contains("Synthetic Gemini title"), "{list}");
    assert!(list.contains("Redacted test request"), "{list}");
    assert!(list.contains(">gemini</td>"), "{list}");
    assert!(list.contains(">codex</td>"), "{list}");
    assert_eq!(list.matches(">Shared</td>").count(), 2, "{list}");

    let (status, transcript) = get(&app, &format!("/sessions/{gemini_id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        transcript
            .matches("<strong>Gemini information</strong>")
            .count(),
        2
    );
    assert!(
        transcript.contains(
            "<details class=\"message info\"><summary><strong>Gemini information</strong>"
        ),
        "{transcript}"
    );
    assert!(
        transcript.contains(
            "<details class=\"message warning\" open><summary><strong>Gemini warning</strong>"
        ),
        "{transcript}"
    );
    assert!(
        transcript.contains(
            "<details class=\"message user\"><summary><strong>Gemini session context</strong>"
        ),
        "{transcript}"
    );
    assert_eq!(
        transcript
            .matches("<strong>Gemini session context</strong>")
            .count(),
        2,
        "{transcript}"
    );
    for ordinary in [
        "Synthetic Gemini request",
        "Synthetic Gemini response",
        "Synthetic resumed Gemini information",
        "read_file",
        "Synthetic tool output",
    ] {
        assert!(
            transcript.contains(ordinary),
            "missing {ordinary}: {transcript}"
        );
    }
    assert!(!transcript.contains("rewound message"), "{transcript}");
}

#[tokio::test]
async fn operational_metrics_are_authenticated_bounded_and_content_free_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'codex','Codex'),(2,'gemini','Gemini CLI'),(3,'PRIVATE_SENTINEL_AGENT','PRIVATE_SENTINEL');
        INSERT INTO hosts VALUES(1,'PRIVATE_SENTINEL_HOST');
        INSERT INTO users VALUES(1,1,'PRIVATE_SENTINEL_USER');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home,source_key) VALUES
          (1,1,1,'PRIVATE_SENTINEL_CODEX_HOME','source-1'),
          (2,2,1,'PRIVATE_SENTINEL_GEMINI_HOME','source-2'),
          (3,3,1,'PRIVATE_SENTINEL_OTHER_HOME','source-3');
        INSERT INTO ingest_runs(id,started_at,finished_at,status,files_seen,errors,failure_reason) VALUES
          (1,'2026-01-01T00:00:00Z','2026-01-01T00:00:01Z','complete',3,0,NULL),
          (2,'2026-01-02T00:00:00Z','2026-01-02T00:00:02Z','PRIVATE_SENTINEL_STATUS',0,1,'PRIVATE_SENTINEL_REASON');
        INSERT INTO source_files(id,instance_id,ingest_run_id,path,kind,parse_status,parse_error,observed_at) VALUES
          (1,1,1,'PRIVATE_SENTINEL_CODEX_PATH','sessions','ok',NULL,datetime('now')),
          (2,2,1,'PRIVATE_SENTINEL_GEMINI_PATH','chats','partial','PRIVATE_SENTINEL_ERROR',datetime('now')),
          (3,3,1,'PRIVATE_SENTINEL_OTHER_PATH','other','PRIVATE_SENTINEL_STATE','PRIVATE_SENTINEL_ERROR',NULL);
        INSERT INTO sessions(id,instance_id,source_file_id,external_id,stable_id,title,model,status,cwd) VALUES
          (1,1,1,'PRIVATE_SENTINEL_ID_1','stable-1','PRIVATE_SENTINEL_TITLE_1','gpt-5.3-codex','complete','PRIVATE_SENTINEL_CWD'),
          (2,2,2,'PRIVATE_SENTINEL_ID_2','stable-2','PRIVATE_SENTINEL_TITLE_2','gemini-2.5-pro','unknown','PRIVATE_SENTINEL_CWD'),
          (3,3,3,'PRIVATE_SENTINEL_ID_3','stable-3','PRIVATE_SENTINEL_TITLE_3','PRIVATE_SENTINEL_MODEL','PRIVATE_SENTINEL_SESSION_STATUS','PRIVATE_SENTINEL_CWD');
        INSERT INTO messages(session_id,sequence,role,content,raw_json) VALUES
          (3,0,'user','PRIVATE_SENTINEL_PROMPT','PRIVATE_SENTINEL_RAW');
        INSERT INTO session_usage(session_id,input_tokens,output_tokens,cached_input_tokens,reasoning_output_tokens,total_tokens,snapshot_count,per_turn_observation_count,reset_count,duplicate_count,missing_count,inconsistent_count) VALUES
          (1,100,20,40,5,120,1,0,0,0,0,0),
          (2,NULL,NULL,NULL,NULL,NULL,1,1,0,0,1,0),
          (3,7,3,2,NULL,10,1,0,0,0,0,0);
        INSERT INTO tool_calls(id,session_id,sequence,tool_name,arguments,status,kind) VALUES
          (1,1,0,'PRIVATE_SENTINEL_TOOL','PRIVATE_SENTINEL_ARGUMENTS','complete','tool'),
          (2,1,1,'PRIVATE_SENTINEL_TOOL','PRIVATE_SENTINEL_ARGUMENTS','called','tool'),
          (3,2,0,'PRIVATE_SENTINEL_TOOL','PRIVATE_SENTINEL_ARGUMENTS','failed','tool'),
          (4,3,0,'PRIVATE_SENTINEL_TOOL','PRIVATE_SENTINEL_ARGUMENTS','complete','tool');
        INSERT INTO tool_results(session_id,source_sequence,tool_call_id,output,outcome) VALUES
          (1,0,1,'PRIVATE_SENTINEL_OUTPUT','observed'),
          (2,0,3,'PRIVATE_SENTINEL_OUTPUT','failed'),
          (3,0,4,'PRIVATE_SENTINEL_OUTPUT','PRIVATE_SENTINEL_OUTCOME');
        INSERT INTO turns(session_id,ordinal,start_kind,outcome) VALUES
          (1,0,'user_activity','complete'),
          (2,0,'user_activity','unclosed'),
          (3,0,'user_activity','PRIVATE_SENTINEL_TURN');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let credentials = crate::auth::Credentials::load(&auth).unwrap();
    let app = router(pool.clone(), credentials.clone());

    let response = authenticated_response(&app, "/metrics").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; version=0.0.4; charset=utf-8"
    );
    let body = String::from_utf8(
        to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    for expected in [
        "agentlens_indexed_sessions{agent=\"codex\",status=\"complete\"} 1",
        "agentlens_indexed_sessions{agent=\"other\",status=\"other\"} 1",
        "agentlens_indexed_source_files{agent=\"gemini\",state=\"partial\",freshness=\"recent\"} 1",
        "agentlens_indexed_tool_outcomes{agent=\"codex\",outcome=\"unknown\"} 1",
        "agentlens_indexed_tool_outcomes{agent=\"gemini\",outcome=\"failed\"} 1",
        "agentlens_indexed_turn_outcomes{agent=\"gemini\",outcome=\"unclosed\"} 1",
        "agentlens_last_ingest_info{status=\"unknown\",reason=\"none\"} 1",
        "agentlens_indexed_usage_tokens{agent=\"codex\",model_family=\"gpt\",kind=\"total\"} 120",
        "agentlens_indexed_usage_sessions{agent=\"gemini\",model_family=\"gemini\",kind=\"total\",availability=\"unavailable\"} 1",
    ] {
        assert!(body.contains(expected), "missing {expected}: {body}");
    }
    assert!(body.len() < 128 * 1024);
    assert!(body.ends_with('\n'));
    assert!(!body.contains("PRIVATE_SENTINEL"), "{body}");
    assert!(!body.contains("stable-"), "{body}");
    let mut completed_families = std::collections::HashSet::new();
    let mut current_family = "";
    for line in body.lines().filter(|line| !line.starts_with('#')) {
        let family = line.split(['{', ' ']).next().unwrap();
        if family != current_family {
            assert!(
                !completed_families.contains(family),
                "metric family {family} is not contiguous: {body}"
            );
            if !current_family.is_empty() {
                completed_families.insert(current_family);
            }
            current_family = family;
        }
    }

    let restarted = router(pool, credentials);
    let (_, restarted_body) = get(&restarted, "/metrics").await;
    assert_eq!(body, restarted_body);
}

#[tokio::test]
async fn operational_metrics_reconstruct_across_full_rebuilds() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source/synthetic-host/synthetic-user");
    let codex = source.join(".codex/sessions");
    let gemini = source.join(".gemini/tmp/project/chats");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::create_dir_all(&gemini).unwrap();
    std::fs::write(
        codex.join("session.jsonl"),
        include_bytes!("../../tests/fixtures/codex/rollout.jsonl"),
    )
    .unwrap();
    std::fs::write(
        gemini.join("session.jsonl"),
        include_bytes!("../../tests/fixtures/gemini/session.jsonl"),
    )
    .unwrap();
    let database = dir.path().join("index.sqlite");

    let first = crate::db::begin_rebuild(&database).await.unwrap();
    crate::ingest::ingest_data_root(first.pool(), &dir.path().join("source"))
        .await
        .unwrap();
    first.publish().await.unwrap();
    let first_pool = crate::db::open(&database).await.unwrap();
    let first_metrics = crate::metrics::render(&first_pool).await.unwrap();
    first_pool.close().await;

    let second = crate::db::begin_rebuild(&database).await.unwrap();
    crate::ingest::ingest_data_root(second.pool(), &dir.path().join("source"))
        .await
        .unwrap();
    second.publish().await.unwrap();
    let second_pool = crate::db::open(&database).await.unwrap();
    let second_metrics = crate::metrics::render(&second_pool).await.unwrap();

    let stable_lines = |body: &str| {
        body.lines()
            .filter(|line| {
                !line.starts_with("agentlens_last_ingest_duration_seconds ")
                    && !line.starts_with("agentlens_last_ingest_finished_timestamp_seconds ")
            })
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(stable_lines(&first_metrics), stable_lines(&second_metrics));
    assert!(
        second_metrics.contains("agentlens_ingest_runs{status=\"complete\",reason=\"none\"} 1")
    );
    assert!(
        second_metrics
            .contains("agentlens_indexed_sessions{agent=\"codex\",status=\"complete\"} 1")
    );
    assert!(
        second_metrics
            .contains("agentlens_indexed_sessions{agent=\"gemini\",status=\"unknown\"} 1")
    );
}

#[tokio::test]
async fn source_health_is_bounded_sanitised_and_hides_direct_home_origins() {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO agents VALUES(1,'synthetic-agent','Synthetic');
        INSERT INTO hosts VALUES(1,'PRIVATE_HOST');
        INSERT INTO users VALUES(1,1,'PRIVATE_USER');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home,source_key)
          VALUES(1,1,1,'/PRIVATE_HOME','src_synthetic');
        INSERT INTO ingest_runs(id,started_at,finished_at,status,files_seen,errors,source_layout)
          VALUES(1,'2026-01-01 00:00:00','2026-01-01 00:00:05','complete',102,2,'direct-codex-home');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    for id in 1..=102 {
        let (status, error, observed) = match id {
            1 => (
                "partial",
                Some("PRIVATE malformed record at /PRIVATE_PATH"),
                "datetime('now')",
            ),
            2 => (
                "error",
                Some("PRIVATE SECRET UNKNOWN FAILURE"),
                "datetime('now','+1 day')",
            ),
            _ => ("ok", None, "datetime('now','-1 hour')"),
        };
        let sql = format!(
            "INSERT INTO source_files(id,instance_id,ingest_run_id,path,kind,observed_at,parse_status,parse_error) VALUES(?,1,1,?,'sessions',{observed},?,?)"
        );
        sqlx::query(&sql)
            .bind(id)
            .bind(format!("/PRIVATE_PATH/{id}.jsonl"))
            .bind(status)
            .bind(error)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO sessions(instance_id,source_file_id,external_id,stable_id,title) VALUES(1,3,'PRIVATE_NATIVE','session-health','PRIVATE_TITLE')")
        .execute(&pool)
        .await
        .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());

    let (status, first) = get(&app, "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert!(first.contains("Source health"), "{first}");
    assert!(first.contains("malformed_records"), "{first}");
    assert!(first.contains("import_failed"), "{first}");
    assert!(first.contains("clock skew"), "{first}");
    assert!(first.contains("Transcript unavailable"), "{first}");
    assert!(
        first.contains("href=\"/sessions/session-health\">Transcript</a>"),
        "{first}"
    );
    assert!(first.contains("102"), "{first}");
    assert_eq!(first.matches("<code>file_").count(), 50);
    assert!(first.contains("/health?page=2"), "{first}");
    for private in [
        "PRIVATE_PATH",
        "PRIVATE SECRET",
        "PRIVATE_HOST",
        "PRIVATE_USER",
        "PRIVATE_HOME",
        "PRIVATE_TITLE",
        "PRIVATE_NATIVE",
    ] {
        assert!(!first.contains(private), "leaked {private}: {first}");
    }
    assert!(!first.contains("<th>Host</th>"), "{first}");
    assert!(!first.contains("<th>User</th>"), "{first}");

    let (status, second) = get(&app, "/health?page=3").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second.matches("<code>file_").count(), 2);
    assert!(second.contains("/health?page=2"), "{second}");
    assert!(
        second.len() < 32 * 1024,
        "health page was {} bytes",
        second.len()
    );
}

#[test]
fn every_setup_marker_and_notice_has_correct_initial_and_resumed_rendering() {
    let markers = crate::sources::codex::SETUP_MESSAGE_PRESENTATIONS
        .iter()
        .map(|(prefix, title)| (*prefix, *title, false))
        .chain([
            ("<turn_aborted>", "Turn interrupted", true),
            ("<user_action>", "User action", true),
        ]);
    for (prefix, title, open) in markers {
        for resumed in [false, true] {
            let mut messages = Vec::new();
            if resumed {
                messages.push(message(0, "user", "request"));
                messages.push(message(1, "assistant", "reply"));
            }
            messages.push(message(2, "user", &format!("  {prefix}\nsynthetic")));
            messages.push(message(3, "assistant", "next reply"));
            let message_count = messages.len() as i64;
            let html = SessionTemplate {
                session: SessionRow {
                    id: 1,
                    stable_id: "stable-session".into(),
                    agent_kind: "codex".into(),
                    external_id: "synthetic".into(),
                    title: "Synthetic title".into(),
                    started_at: None,
                    last_activity: None,
                    model: None,
                    status: None,
                    cwd: None,
                    project: None,
                    archive_state: "unknown".into(),
                    hostname: "host".into(),
                    os_user: "user".into(),
                    message_count,
                    match_sequence: None,
                    match_snippet: None,
                },
                segments: group_transcript(messages),
                generated_images: vec![],
                event_options: vec![],
                show_origin: true,
                pagination: no_pagination(),
                live: test_live_status(),
            }
            .render()
            .unwrap();
            let open_attribute = if open { " open" } else { "" };
            assert!(
                html.contains(&format!(
                    "<details class=\"message user\"{open_attribute}><summary><strong>{title}</strong>"
                )),
                "{prefix}, resumed={resumed}"
            );
            let expected_count = if resumed { 4 } else { 2 };
            assert_eq!(
                html.matches("<details").count(),
                expected_count,
                "setup must separate assistant groups: {prefix}, resumed={resumed}"
            );
            assert_eq!(
                html.matches(" open>").count(),
                expected_count - usize::from(!open),
                "{prefix}, resumed={resumed}"
            );
        }
    }
}

fn message(sequence: i64, role: &str, content: &str) -> MessageRow {
    MessageRow {
        sequence,
        timestamp: None,
        role: role.into(),
        content: content.into(),
        content_truncated: false,
    }
}

fn no_pagination() -> Pagination {
    Pagination {
        page: 1,
        previous_href: None,
        next_href: None,
    }
}

#[tokio::test]
async fn refreshed_deletions_disappear_from_lists_and_direct_transcript_urls() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sources/host/user/.codex/sessions");
    std::fs::create_dir_all(&source).unwrap();
    let path = source.join("synthetic.jsonl");
    std::fs::write(
        &path,
        include_bytes!("../../tests/fixtures/codex/rollout.jsonl"),
    )
    .unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    crate::ingest::ingest_data_root(&pool, &dir.path().join("sources"))
        .await
        .unwrap();
    let searchable: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM message_search WHERE message_search MATCH 'redacted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(searchable, 2);
    let id: String = sqlx::query_scalar("SELECT stable_id FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool.clone(), crate::auth::Credentials::load(&auth).unwrap());
    assert_eq!(
        get(&app, &format!("/sessions/{id}")).await.0,
        StatusCode::OK
    );
    assert!(
        get(&app, "/sessions")
            .await
            .1
            .contains(&format!("href=\"/sessions/{id}\""))
    );
    std::fs::remove_file(path).unwrap();
    crate::ingest::ingest_data_root(&pool, &dir.path().join("sources"))
        .await
        .unwrap();
    let searchable: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM message_search WHERE message_search MATCH 'redacted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(searchable, 0, "cascade deletion must update transcript FTS");
    assert_eq!(
        get(&app, &format!("/sessions/{id}")).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(
        !get(&app, "/sessions")
            .await
            .1
            .contains(&format!("href=\"/sessions/{id}\""))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn internal_errors_are_generic_and_server_diagnostics_are_sanitized() {
    let dir = tempfile::tempdir().unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    pool.close().await;
    let auth = dir.path().join("auth.json");
    std::fs::write(
        &auth,
        r#"{"username":"synthetic","password":"private-login-secret"}"#,
    )
    .unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    let authorization = format!(
        "Basic {}",
        STANDARD.encode("synthetic:private-login-secret")
    );
    let logs = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let dispatch = tracing::Dispatch::new(subscriber);
    let _guard = tracing::dispatcher::set_default(&dispatch);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/sessions?model=private-transcript-secret")
                .header(header::AUTHORIZATION, &authorization)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        "Internal server error"
    );

    let response = WebError::database(
        "load synthetic record",
        sqlx::Error::Protocol("private-database-secret".into()),
    )
    .into_response();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        "Internal server error"
    );

    let logs = logs.text();
    assert!(logs.contains("load source layout"), "{logs}");
    assert!(logs.contains("pool_closed"), "{logs}");
    assert!(logs.contains("load synthetic record"), "{logs}");
    assert!(logs.contains("protocol"), "{logs}");
    for private in [
        "private-login-secret",
        "private-transcript-secret",
        "private-database-secret",
        &authorization,
    ] {
        assert!(!logs.contains(private), "logs disclosed {private}: {logs}");
    }
}

#[tokio::test]
async fn auto_review_models_are_hidden_from_lists_filters_and_direct_urls() {
    let (dir, app) = seeded_app().await;
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    for (id, model) in [
        (4, Some("codex-auto-review")),
        (5, Some("codex-auto-review-test")),
        (6, None),
        (7, Some("ordinary-codex-auto-review")),
    ] {
        sqlx::query("INSERT INTO sessions(id,instance_id,external_id,stable_id,title,model) VALUES(?,1,?,?,?,?)")
            .bind(id)
            .bind(format!("synthetic-{id}"))
            .bind(id.to_string())
            .bind(format!("Synthetic {id}"))
            .bind(model)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO messages(session_id,sequence,role,content) VALUES(?,0,'assistant',?)",
        )
        .bind(id)
        .bind(format!("synthetic conversation private-hidden-{id}"))
        .execute(&pool)
        .await
        .unwrap();
    }
    for query in [
        "",
        "?model=codex-auto-review",
        "?model=codex-auto-review-test",
        "?host=host-a",
    ] {
        let (status, html) = get(&app, &format!("/sessions{query}")).await;
        assert_eq!(status, StatusCode::OK);
        for id in [4, 5] {
            assert!(
                !html.contains(&format!("href=\"/sessions/{id}\"")),
                "hidden session leaked for {query}"
            );
        }
        assert!(
            !html.contains("<option value=\"codex-auto-review"),
            "hidden model leaked into filter options"
        );
    }
    for id in [4, 5] {
        let (status, html) = get(&app, &format!("/sessions/{id}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(!html.contains("synthetic conversation"));
        assert_eq!(
            get(&app, &format!("/sessions/{id}/live-status")).await.0,
            StatusCode::NOT_FOUND
        );
    }
    let (_, hidden_search) = get(&app, "/sessions?q=private-hidden-4").await;
    assert!(hidden_search.contains("No sessions match these filters."));
    assert!(!hidden_search.contains("href=\"/sessions/4\""));
    assert!(!hidden_search.contains("class=\"search-preview\""));
    sqlx::raw_sql(
        "
        INSERT INTO agents VALUES(2,'other-agent','Other agent');
        INSERT INTO agent_instances(id,agent_id,user_id,source_home) VALUES(3,2,1,'other-agent-home');
        INSERT INTO sessions(id,instance_id,external_id,stable_id,title,model)
          VALUES(8,3,'other-session','8','Other session','codex-auto-review');
        ",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (_, html) = get(&app, "/sessions").await;
    for id in [1, 2, 3, 6, 7, 8] {
        assert!(
            html.contains(&format!("href=\"/sessions/{id}\"")),
            "ordinary or unknown model must remain visible"
        );
        assert_eq!(
            get(&app, &format!("/sessions/{id}")).await.0,
            StatusCode::OK
        );
    }
    let (_, filtered) = get(&app, "/sessions?model=codex-auto-review").await;
    assert!(filtered.contains("href=\"/sessions/8\""));
    assert!(filtered.contains("<option value=\"codex-auto-review\" selected>"));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions")
            .fetch_one(&pool)
            .await
            .unwrap(),
        8,
        "visibility must not remove indexed data"
    );
}

#[tokio::test]
async fn import_masking_protects_storage_search_and_rendered_initial_and_resumed_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("sources/.codex");
    let path = home.join("sessions/masked.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let database = dir.path().join("masked.sqlite");
    let pool = crate::db::open(&database).await.unwrap();
    let policy = crate::redaction::Policy::parse(br#"{"global":[{"id":"literal","type":"exact","value":"synthetic-private"},{"id":"field","type":"field","value":"password"}]}"#).unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let app = router(pool.clone(), crate::auth::Credentials::load(&auth).unwrap());
    for resumed in [false, true] {
        let mut records = vec![
            serde_json::json!({"type":"session_meta","payload":{"id":"masked-session","cwd":"/workspace/synthetic-private","unknown":{"password":"field-private"}}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"ordinary conversation synthetic-private"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"function_call","call_id":"call-1","name":"test_tool","arguments":"{\"password\":\"field-private\",\"ordinary\":true}"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"call-1","output":"synthetic-private ordinary result"}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"task_complete"}}),
        ];
        if resumed {
            records.push(serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"ordinary resumed synthetic-private"}]}}));
        }
        let input = records
            .into_iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, &input).unwrap();
        let report = crate::ingest::ingest_with_policy(&pool, &home, &policy)
            .await
            .unwrap();
        assert_eq!((report.sessions, report.errors), (1, 0));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            input,
            "raw sources must remain immutable"
        );
        for query in [
            "SELECT coalesce(cwd,'') || title || coalesce(raw_metadata,'') FROM sessions",
            "SELECT content || raw_json FROM messages",
            "SELECT coalesce(arguments,'') || coalesce(output,'') || raw_json FROM tool_calls",
            "SELECT coalesce(output,'') || raw_json FROM tool_results",
            "SELECT raw_json FROM turn_events",
        ] {
            let rows: Vec<String> = sqlx::query_scalar(query).fetch_all(&pool).await.unwrap();
            assert!(!rows.is_empty(), "expected indexed evidence for {query}");
            assert!(
                rows.iter()
                    .all(|r| !r.contains("synthetic-private") && !r.contains("field-private")),
                "sensitive text survived in {query}"
            );
        }
        let matches: i64 = sqlx::query_scalar("SELECT count(*) FROM message_search WHERE message_search MATCH '\"synthetic-private\"'").fetch_one(&pool).await.unwrap();
        assert_eq!(matches, 0, "search must never index the original secret");
        let stable: String = sqlx::query_scalar("SELECT stable_id FROM sessions")
            .fetch_one(&pool)
            .await
            .unwrap();
        let (status, html) = get(&app, &format!("/sessions/{stable}")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("ordinary conversation"));
        assert!(html.contains("REDACTED"));
        assert!(!html.contains("synthetic-private") && !html.contains("field-private"));
        if resumed {
            assert!(html.contains("ordinary resumed"));
        }
        let skipped = crate::ingest::ingest_with_policy(&pool, &home, &policy)
            .await
            .unwrap();
        assert_eq!(skipped.skipped, 1);
    }
    let changes = crate::redaction::Policy::parse(
        br#"{"global":[{"id":"new","type":"exact","value":"ordinary"}]}"#,
    )
    .unwrap();
    assert!(
        crate::ingest::ingest_with_policy(&pool, &home, &changes)
            .await
            .is_err(),
        "policy changes must require a clean rebuild even when source bytes are unchanged"
    );
    assert!(
        crate::redaction::Policy::default()
            .validate_index(&pool)
            .await
            .is_err(),
        "omitting the policy must not disable masking on an existing index"
    );
    assert!(policy.validate_index(&pool).await.is_ok());
    pool.close().await;
    let bytes = std::fs::read(&database).unwrap();
    for secret in [b"synthetic-private".as_slice(), b"field-private"] {
        assert!(
            !bytes.windows(secret.len()).any(|window| window == secret),
            "secret reached SQLite pages"
        );
    }
}

#[tokio::test]
async fn chatgpt_export_renders_initial_and_followup_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conversations.json");
    let node = |parent: serde_json::Value, role: &str, text: &str| {
        serde_json::json!({
            "parent": parent, "message": {"author": {"role": role}, "content": {"content_type": "text", "parts": [text]}}
        })
    };
    std::fs::write(&path, serde_json::json!([{
        "id": "synthetic", "title": "Synthetic ChatGPT", "current_node": "four",
        "mapping": {
            "one": node(serde_json::Value::Null, "user", "Initial synthetic question"),
            "two": node(serde_json::json!("one"), "assistant", "Initial synthetic answer"),
            "three": node(serde_json::json!("two"), "user", "Later synthetic question"),
            "four": node(serde_json::json!("three"), "assistant", "Later synthetic answer <script>unsafe</script>")
        }
    }]).to_string()).unwrap();
    let pool = crate::db::open(&dir.path().join("index.sqlite"))
        .await
        .unwrap();
    crate::ingest::ingest_data_root(&pool, &path).await.unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(&auth, r#"{"username":"synthetic","password":"password"}"#).unwrap();
    let stable: String = sqlx::query_scalar("SELECT stable_id FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = router(pool, crate::auth::Credentials::load(&auth).unwrap());
    let (status, html) = get(&app, &format!("/sessions/{stable}")).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    for text in [
        "Initial synthetic question",
        "Initial synthetic answer",
        "Later synthetic question",
        "Later synthetic answer",
    ] {
        assert!(
            html.contains(text),
            "ChatGPT transcript must display {text}"
        );
    }
    assert!(!html.contains("<script>unsafe</script>"));
}
