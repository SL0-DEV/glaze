//! Exercise the actual WASM with two fixture grants. Do not dispatch the resulting
//! network or process effects. The local environment is deliberately unavailable.
use crate::runtime::exports::glaze::plugin::lifecycle::{Event, FaceOpen};
use crate::runtime::glaze::plugin::{
    types::SizeClass,
    websocket::{Message, SocketEvent},
};
use crate::{
    caps,
    runtime::{Effect, Manifest, Runtime},
};
use serde_json::{Value, json};

fn frame(id: u64, body: Value) -> Event {
    Event::Socket(SocketEvent::Message((id, Message::Text(body.to_string()))))
}
fn rendered(effects: &[Effect], which: &str) -> String {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::View(id, face) if id == which => Some(serde_json::to_string(face).unwrap()),
            _ => None,
        })
        .expect("component redrew the requested face")
}

#[test]
fn paired_environments_keep_independent_streams_and_exclude_dropped_peers() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/t3");
    let mut manifest = Manifest::load(&dir)?;
    manifest.id = format!("t3-test-{}", std::process::id());
    manifest
        .permissions
        .retain(|p| !p.starts_with("file:") && !p.starts_with("process:"));
    let scratch = std::env::temp_dir().join(&manifest.id);
    let runtime = Runtime::new(scratch.join("cache"), scratch.join("data"))?;
    let (component, _) = runtime.component(&manifest, &dir)?;
    let machines = json!([
        {"id":"one","label":"Laptop","url":"https://one.test"},
        {"id":"two","label":"Desk","url":"https://two.test"}
    ]);
    let settings = json!({"machines":machines.to_string()}).to_string();
    let result = (|| -> anyhow::Result<()> {
        for id in ["one", "two"] {
            let fixture = json!({"url":format!("https://{id}.test"),"token":"fixture"});
            caps::secret_set(&manifest.id, &format!("peer/{id}"), &fixture.to_string())
                .map_err(anyhow::Error::msg)?;
        }
        let mut instance =
            runtime.instantiate_with_settings(&manifest, &component, None, &settings)?;
        let mut sockets = std::collections::BTreeMap::new();
        for face in ["usage", "running", "attention", "status"] {
            let effects = instance.event(&Event::Open(FaceOpen {
                instance: face.into(),
                face: face.into(),
                size: SizeClass::Large,
                settings: settings.clone(),
            }))?;
            for effect in effects {
                if let Effect::Socket { id, request } = effect {
                    assert_eq!(request.headers[0].1, "Bearer fixture");
                    assert!(sockets.insert(request.url, id).is_none());
                }
            }
        }
        assert_eq!(sockets.len(), 2);
        let mut last = Vec::new();
        for (peer, cost) in [("one", 3), ("two", 5)] {
            let socket = sockets[&format!("wss://{peer}.test/ws?orchestrationProtocol=2")];
            instance.event(&Event::Socket(SocketEvent::Opened(socket)))?;
            instance.event(&frame(socket, json!({"_tag":"Exit","requestId":"metadata","exit":{"_tag":"Success","value":{"environment":{"environmentId":peer}}}})))?;
            instance.event(&frame(socket, json!({"_tag":"Chunk","requestId":"1","values":[{"kind":"snapshot","snapshot":{
                "schemaVersion":2,"snapshotSequence":1,"projects":[],"threads":[{
                    "id":"shared","projectId":"p","title":peer,"providerInstanceId":"codex","status":"running","updatedAt":"2026-11-02T16:30:00Z"
                }]}}]})))?;
            last = instance.event(&frame(
                socket,
                json!({"_tag":"Exit","requestId":"r1","exit":{"_tag":"Success","value":{
                    "buckets":[{"provider":"codex","model":"example","costUsd":cost,"sessions":2}]
                }}}),
            ))?;
        }
        let threads = rendered(&last, "running");
        assert!(
            threads.contains("@one/shared")
                && threads.contains("@two/shared")
                && threads.contains("Laptop")
                && threads.contains("Desk")
        );
        assert!(rendered(&last, "status").contains("2 running"));
        assert!(rendered(&last, "usage").contains("$8.00"));
        let id = sockets["wss://one.test/ws?orchestrationProtocol=2"];
        let after = instance.event(&Event::Socket(SocketEvent::Closed((id, None))))?;
        assert!(rendered(&after, "usage").contains("$5.00"));
        assert!(rendered(&after, "usage").contains("1/3 machines"));
        assert!(!rendered(&after, "running").contains("Laptop"));
        assert!(instance.save()?.is_empty());
        Ok(())
    })();
    for id in ["one", "two"] {
        let _ = caps::secret_remove(&manifest.id, &format!("peer/{id}"));
    }
    result
}
