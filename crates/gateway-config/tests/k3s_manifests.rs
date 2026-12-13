//! Offline checks of deploy/k3s manifests (no cluster needed): valid YAML, embedded
//! gateway config parses, Pod Security `restricted` fields are present.
use serde::Deserialize;
use serde_norway::Value;

fn docs(src: &str) -> Vec<Value> {
    serde_norway::Deserializer::from_str(src)
        .map(|d| Value::deserialize(d).expect("valid yaml"))
        .collect()
}

#[test]
fn k3s_manifests_are_valid_and_restricted() {
    let gw = docs(include_str!("../../../deploy/k3s/gateway.yaml"));
    let up = docs(include_str!("../../../deploy/k3s/upstream.yaml"));
    let cm = gw.iter().find(|d| d["kind"] == "ConfigMap").unwrap();
    let cfg = cm["data"]["gateway.yaml"].as_str().unwrap();
    gateway_config::parse(cfg).expect("embedded gateway config is valid");

    let mut deployments = 0;
    for d in gw
        .iter()
        .chain(up.iter())
        .filter(|d| d["kind"] == "Deployment")
    {
        deployments += 1;
        let pod = &d["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
        assert_eq!(
            pod["securityContext"]["seccompProfile"]["type"],
            "RuntimeDefault"
        );
        for c in pod["containers"].as_sequence().unwrap() {
            assert_eq!(c["securityContext"]["allowPrivilegeEscalation"], false);
            assert_eq!(c["securityContext"]["capabilities"]["drop"][0], "ALL");
            assert!(c["resources"]["requests"]["cpu"].is_string(), "requests");
            assert!(c["resources"]["limits"]["memory"].is_string(), "limits");
        }
    }
    assert_eq!(deployments, 5);
    let g = gw.iter().find(|d| d["kind"] == "Deployment").unwrap();
    let c = &g["spec"]["template"]["spec"]["containers"][0];
    assert_eq!(c["livenessProbe"]["httpGet"]["path"], "/healthz");
    assert_eq!(c["readinessProbe"]["httpGet"]["path"], "/healthz");
    let parsed = gateway_config::parse(cfg).unwrap();
    let grace = g["spec"]["template"]["spec"]["terminationGracePeriodSeconds"]
        .as_u64()
        .unwrap();
    assert!(
        grace
            >= parsed.shutdown.grace_period_seconds
                + parsed.shutdown.graceful_shutdown_timeout_seconds
    );
}
