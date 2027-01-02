//! Provision one throwaway project using the same restricted grants as
//! integration tests. The launcher owns the disposable cluster lifetime.
#[path = "../tests/integration/postgres/fixture.rs"]
#[allow(dead_code)]
mod fixture;

fn main() {
    let db = fixture::Fixture::new();
    let role = if std::env::var_os("ORION__CONTROL__CATALOG_KEY").is_some() {
        db.grant_catalog();
        format!("{}_publisher", db.name)
    } else {
        db.name.clone()
    };
    db.owner()
        .batch_execute(&format!("CREATE ROLE orion_http LOGIN IN ROLE {role}"))
        .unwrap();
    println!(
        "{}",
        serde_json::json!({
            "database": db.name, "org": db.scope.org, "project": db.scope.project
        })
    );
}
