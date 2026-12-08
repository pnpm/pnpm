//! The Maven 2 repository surface: hosted artifact & checksum uploads,
//! `maven-metadata.xml`, immutable releases, mutable `-SNAPSHOT` updates,
//! coordinate verification, package ownership, admin deletion, and upstream proxy.

mod disambiguation;
mod hosted;
mod upstream;

use crate::ecosystem as common;
use axum::{
    body::Body,
    http::{
        Request,
        header,
    },
};
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use common::{
    HostedSource,
    mixed_router_config,
};
use pnpr::{
    Config,
    Ecosystem,
};
use std::path::PathBuf;

fn maven_config(storage: PathBuf, upstream_url: &str) -> Config {
    mixed_router_config(
        storage,
        Ecosystem::Maven,
        HostedSource {
            name: "internal",
            namespace: "maven",
            access: "$all",
            packages: &["com.example/*"],
        },
        ("central", upstream_url),
    )
}

fn pom_xml(group_id: &str, artifact_id: &str, version: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>{group_id}</groupId>
  <artifactId>{artifact_id}</artifactId>
  <version>{version}</version>
  <packaging>jar</packaging>
</project>
"#,
    )
    .into_bytes()
}

fn put_req(path: &str, body: Vec<u8>, auth_header: Option<&str>) -> Request<Body> {
    let mut builder = Request::put(path);
    if let Some(auth) = auth_header {
        builder = builder.header(header::AUTHORIZATION, auth);
    }
    builder.body(Body::from(body)).unwrap()
}

fn basic_auth(user: &str, pass: &str) -> String {
    format!("Basic {}", BASE64_STANDARD.encode(format!("{user}:{pass}")))
}
