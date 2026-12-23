use crate::IpcError;
use serde::de::DeserializeOwned;
use serde_json::Value;

// IPC v1 has only named records and scalar leaves. Serde also accepts positional
// arrays for structs. Reject those at every depth, before decoding a command.
pub fn decode<T: DeserializeOwned>(body: &Value) -> Result<T, IpcError> {
    fn named(v: &Value) -> bool {
        match v {
            Value::Array(_) => false,
            Value::Object(fields) => fields.values().all(named),
            _ => true,
        }
    }
    if !body.is_object() || !named(body) {
        return Err(IpcError::Invalid);
    }
    serde_json::from_value(body.clone()).map_err(|_| IpcError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;
    use serde_json::json;
    #[test]
    fn rust_matches_published_wire_manifest() {
        let schema = descriptor();
        let published: Value =
            serde_json::from_str(include_str!("../desktop.schema.json")).unwrap();
        assert_eq!(schema["protocol"], published["protocol"]);
        for (kind, fields) in [("commands", true), ("types", false)] {
            let items = schema[kind].as_object().unwrap();
            assert_eq!(items.len(), published[kind].as_object().unwrap().len());
            for (name, item) in items {
                let shape = if fields {
                    let mut entry = item.clone();
                    entry.as_object_mut().unwrap().remove("description");
                    entry
                } else {
                    item["fields"].clone()
                };
                assert_eq!(published[kind][name], shape, "stale {kind}.{name}");
            }
        }
    }
    #[test]
    fn old_client_may_omit_decision_but_not_forge_a_grant() {
        let mut payload = json!({"change":{"expected":1,"scene":sample().scene}});
        assert!(decode::<SaveArgs>(&payload)
            .unwrap()
            .change
            .decision
            .is_none());
        payload["grant"] = json!(true);
        assert!(decode::<SaveArgs>(&payload).is_err());
        payload.as_object_mut().unwrap().remove("grant");
        payload["change"]["grant"] = json!(true);
        assert!(decode::<SaveArgs>(&payload).is_err());
        payload["change"].as_object_mut().unwrap().remove("grant");
        payload["change"]["scene"]["note"] = json!([0, 0, "none", 0]);
        assert!(decode::<SaveArgs>(&payload).is_err());
        assert_eq!(
            decode::<NoArgs>(&json!({"grant":true})),
            Err(IpcError::Invalid)
        );
        assert!(decode::<Selection>(&json!({"expected":1})).is_err());
    }
}
