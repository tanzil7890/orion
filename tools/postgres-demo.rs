//! Provision one throwaway project using the same restricted grants as
//! integration tests. The launcher owns the disposable cluster lifetime.
#[path = "../tests/integration/postgres/fixture.rs"]
#[allow(dead_code)]
mod fixture;

fn main() {
    let db = fixture::Fixture::new();
    db.owner()
        .batch_execute(&format!("CREATE ROLE orion_http LOGIN IN ROLE {}", db.name))
        .unwrap();
    println!(
        "{}",
        serde_json::json!({
            "database": db.name, "org": db.scope.org, "project": db.scope.project
        })
    );
}
