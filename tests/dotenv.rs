use keeper::config::read_dotenv;

#[test]
fn parses_common_dotenv_forms() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".env");
    std::fs::write(
        &path,
        "# comment\n\nFIREWORKS_API_KEY=fw-123\nexport OPENAI_API_KEY=\"oa-456\"\nKEEPER_MODEL='accounts/fireworks/models/x'\nQUERY=a=b=c\nEMPTY=\nNO_EQUALS_LINE\n  SPACED = trimmed  \n",
    )
    .unwrap();
    let map = read_dotenv(&path);
    assert_eq!(
        map.get("FIREWORKS_API_KEY").map(String::as_str),
        Some("fw-123")
    );
    assert_eq!(
        map.get("OPENAI_API_KEY").map(String::as_str),
        Some("oa-456")
    );
    assert_eq!(
        map.get("KEEPER_MODEL").map(String::as_str),
        Some("accounts/fireworks/models/x")
    );
    assert_eq!(map.get("QUERY").map(String::as_str), Some("a=b=c"));
    assert_eq!(map.get("EMPTY").map(String::as_str), Some(""));
    assert_eq!(map.get("SPACED").map(String::as_str), Some("trimmed"));
    assert!(!map.contains_key("NO_EQUALS_LINE"));
    assert!(!map.keys().any(|k| k.starts_with('#')));
}

#[test]
fn missing_file_is_empty_map() {
    let map = read_dotenv(std::path::Path::new("/nonexistent/definitely/.env"));
    assert!(map.is_empty());
}
