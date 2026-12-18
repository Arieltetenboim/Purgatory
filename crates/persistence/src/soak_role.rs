//! Grant the existing runtime role onto a schema the channel soak already
//! bootstrapped. The ignored PostgreSQL suite does not run this test: its
//! name is not under `postgres_tests`.

use std::fs;
use std::path::Path;

use crate::postgres::{self, PostgresSettings};

#[test]
#[ignore = "requires the soak admin URL, schema, role name, and output file"]
fn grant_soak_runtime_role_on_an_existing_schema() {
    let admin_url = std::env::var("PURGATORY_TEST_DATABASE_URL").expect("admin url");
    let schema = std::env::var("PURGATORY_DATABASE_SCHEMA").expect("schema");
    let role = std::env::var("PURGATORY_SOAK_RUNTIME_ROLE").expect("role");
    let out = std::env::var("PURGATORY_SOAK_RUNTIME_URL_FILE").expect("url file");
    assert!(
        role.starts_with("p12a_")
            && role
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'),
        "role name {role}"
    );
    let mut admin = postgres::connect_url(&admin_url).expect("admin connection");
    let password = format!(
        "p12a{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(1)
    );
    let create: String = admin
        .query_one(
            "SELECT format('CREATE ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD %L', $1::text, $2::text)",
            &[&role, &password],
        )
        .expect("quote role")
        .get(0);
    admin.batch_execute(&create).expect("create runtime role");
    postgres::grant_runtime(&mut admin, &schema, &role).expect("grant runtime");
    let superuser: bool = admin
        .query_one("SELECT rolsuper FROM pg_roles WHERE rolname = $1", &[&role])
        .expect("role row")
        .get(0);
    assert!(!superuser, "the soak runtime role is a superuser");
    let runtime_url =
        postgres::replace_userinfo(&admin_url, &role, &password).expect("runtime url");
    let settings =
        PostgresSettings::for_tests(runtime_url.clone(), schema).expect("runtime settings");
    assert!(
        postgres::runtime_cannot_create_table(&settings).expect("create-table probe"),
        "the runtime role was able to create a table"
    );
    let path = Path::new(&out);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("url file directory");
    }
    fs::write(path, runtime_url).expect("write runtime url");
}
