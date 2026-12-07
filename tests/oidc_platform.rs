use std::process::Command;

#[test]
fn oidc_preparation_rejects_credentials_before_provider_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("client-secret");
    std::fs::write(&secret, b"synthetic-secret\0").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = serde_json::json!({
        "issuer": "https://identity.example.test/tenant",
        "public_url": "https://lens.example.test",
        "client_id": "synthetic-client",
        "client_authentication": {"method": "client_secret_basic", "secret_file": secret},
        "account_linking": "administrator_provisioned_issuer_subject",
        "permissions": "local_only",
        "logout": "rp_initiated_and_back_channel_required",
        "local_break_glass": true
    });
    std::fs::write(dir.path().join("oidc.json"), config.to_string()).unwrap();
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_agent-lens"))
            .current_dir(dir.path())
            .env_remove("AGENT_LENS_REDACTION_FILE")
            .args(["oidc-check", "--config", "oidc.json", "--prepare"])
            .output()
            .unwrap()
    };
    let result = check();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    #[cfg(unix)]
    assert!(error.contains("OIDC client secret requires"), "{error}");
    #[cfg(not(unix))]
    {
        assert!(error.contains("file protection is unsupported"), "{error}");
        std::fs::write(&secret, b"synthetic-secret").unwrap();
        let valid = check();
        assert!(!valid.status.success());
        let error = String::from_utf8_lossy(&valid.stderr);
        assert!(error.contains("file protection is unsupported"), "{error}");
        assert!(!error.contains("synthetic-secret"));
        assert!(!error.contains(&secret.display().to_string()));
    }
    assert!(!error.contains("synthetic-secret"));
    assert!(!error.contains(&secret.display().to_string()));
    assert!(!dir.path().join("agent-lens.sqlite").exists());
    assert!(!dir.path().join("agent-lens-state.sqlite").exists());
}
