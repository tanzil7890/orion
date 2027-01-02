use orion_application::Principal;
use orion_domain::{OrganizationId, Scope};
use std::{collections::BTreeMap, net::SocketAddrV4};

pub struct Config {
    #[cfg(feature = "dev-postgres")]
    pub database: Option<postgres::Config>,
    #[cfg(feature = "dev-postgres")]
    pub catalog: Option<orion_control::catalog::CatalogKey>,
    #[cfg(all(target_os = "linux", feature = "dev-flash"))]
    pub flash: Option<bool>,
    pub address: SocketAddrV4,
    pub token: String,
    pub principal: Principal,
}
pub fn load() -> Result<Config, &'static str> {
    parse(settings()?)
}

fn settings() -> Result<BTreeMap<String, String>, &'static str> {
    let mut env = BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        if k.as_encoded_bytes().starts_with(b"ORION__") {
            env.insert(
                k.into_string().map_err(|_| "invalid setting")?,
                v.into_string().map_err(|_| "invalid setting")?,
            );
        }
    }
    Ok(env)
}

/// No HTTP token or signing key is accepted by the offline collector.
/// Its private peer-authenticated login has no sandbox access.
#[cfg(feature = "dev-postgres")]
pub fn collect() -> Result<(), &'static str> {
    let mut env = settings()?;
    if env.remove("ORION__ENVIRONMENT").as_deref() != Some("development") {
        return Err("development environment required");
    }
    let scope = Scope {
        org: env
            .remove("ORION__CONTROL__ORG_ID")
            .ok_or("missing organization")?
            .parse()
            .map_err(|_| "invalid organization")?,
        project: env
            .remove("ORION__CONTROL__PROJECT_ID")
            .ok_or("missing project")?
            .parse()
            .map_err(|_| "invalid project")?,
    };
    let db = crate::persistent::database(&mut env)?;
    if !env.is_empty() {
        return Err("unknown Orion setting");
    }
    let client = db
        .connect(postgres::NoTls)
        .map_err(|_| "private database unavailable")?;
    let pool = orion_store::Pool::retention(vec![client]).map_err(|_| "retention role required")?;
    let collected = pool
        .transaction(scope, |r| r.collect_templates())
        .map_err(|code| code.message())?;
    println!("{}", serde_json::json!({"collected":collected}));
    Ok(())
}

fn parse(mut env: BTreeMap<String, String>) -> Result<Config, &'static str> {
    if env.remove("ORION__ENVIRONMENT").as_deref() != Some("development") {
        return Err("development environment required");
    }
    let address: SocketAddrV4 = env
        .remove("ORION__CONTROL__LISTEN_ADDR")
        .unwrap_or_else(|| "127.0.0.1:8080".into())
        .parse()
        .map_err(|_| "invalid development address")?;
    if !address.ip().is_loopback() {
        return Err("loopback required");
    }
    let token = env
        .remove("ORION__CONTROL__TOKEN")
        .ok_or("missing development token")?;
    if !(32..=128).contains(&token.len())
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("use a random token with 32 to 128 URL-safe characters");
    }
    let project = env
        .remove("ORION__CONTROL__PROJECT_ID")
        .ok_or("missing project")?
        .parse()
        .map_err(|_| "invalid project ID")?;
    let runtime = env.remove("ORION__CONTROL__RUNTIME");
    #[cfg(feature = "dev-postgres")]
    let (org, database) = if runtime.as_deref() == Some("postgres-model") {
        let org = env
            .remove("ORION__CONTROL__ORG_ID")
            .ok_or("missing organization")?
            .parse()
            .map_err(|_| "invalid organization ID")?;
        let db = crate::persistent::database(&mut env)?;
        (org, Some(db))
    } else {
        (OrganizationId::generate(), None)
    };
    #[cfg(feature = "dev-postgres")]
    let catalog = if database.is_some() {
        env.remove("ORION__CONTROL__CATALOG_KEY")
            .map(|value| orion_control::catalog::CatalogKey::parse(&value))
            .transpose()?
    } else {
        None
    };
    #[cfg(not(feature = "dev-postgres"))]
    let org = OrganizationId::generate();
    match runtime.as_deref() {
        None => {}
        #[cfg(feature = "dev-postgres")]
        Some("postgres-model") => {}
        #[cfg(all(target_os = "linux", feature = "dev-flash"))]
        Some("flash" | "flash-brokered") => {}
        _ => return Err("unsupported runtime"),
    }
    #[cfg(all(target_os = "linux", feature = "dev-flash"))]
    let flash = match runtime.as_deref() {
        Some("flash") => Some(false),
        Some("flash-brokered") => Some(true),
        _ => None,
    };
    if !env.is_empty() {
        return Err("unknown Orion setting");
    }
    Ok(Config {
        #[cfg(feature = "dev-postgres")]
        database,
        #[cfg(feature = "dev-postgres")]
        catalog,
        #[cfg(all(target_os = "linux", feature = "dev-flash"))]
        flash,
        address,
        token,
        principal: Principal {
            scope: Scope { org, project },
            identity: 1,
        },
    })
}
#[test]
fn fail_closed() {
    let config = BTreeMap::from([
        ("ORION__ENVIRONMENT".into(), "development".into()),
        (
            "ORION__CONTROL__PROJECT_ID".into(),
            orion_domain::ProjectId::generate().to_string(),
        ),
        ("ORION__CONTROL__TOKEN".into(), "a".repeat(32)),
    ]);
    assert!(parse(config.clone()).is_ok());
    let mut flash = config.clone();
    flash.insert("ORION__CONTROL__RUNTIME".into(), "flash".into());
    assert_eq!(
        parse(flash).is_ok(),
        cfg!(all(target_os = "linux", feature = "dev-flash"))
    );
    for (k, v) in [
        ("ORION__UNKNOWN", "true"),
        ("ORION__CONTROL__RUNTIME", "fallback"),
        ("ORION__ENVIRONMENT", "production"),
        ("ORION__CONTROL__TOKEN", "x"),
        ("ORION__CONTROL__LISTEN_ADDR", "0.0.0.0:8080"),
    ] {
        let mut c = config.clone();
        c.insert(k.into(), v.into());
        assert!(parse(c).is_err());
    }
}
