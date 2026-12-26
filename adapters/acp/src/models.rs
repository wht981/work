use crate::rpc::text;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Models {
    pub selected: String,
    pub values: Vec<String>,
}

/// A missing or ambiguous catalogue is not an implicit default model.
pub(super) fn discover(result: &Value) -> Option<Models> {
    let mut options = result
        .get("configOptions")?
        .as_array()?
        .iter()
        .filter(|o| o["category"] == "model");
    let model = options.next()?;
    if options.next().is_some() || model["type"] != "select" {
        return None;
    }
    text(&model["id"]).ok()?;
    let selected = text(&model["currentValue"]).ok()?;
    let items = model["options"].as_array()?;
    let grouped = items.first()?.get("group").is_some();
    let mut values = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let choices = if grouped {
            text(&item["group"]).ok()?;
            if item.get("value").is_some() {
                return None;
            }
            item["options"].as_array()?.as_slice()
        } else {
            std::slice::from_ref(item)
        };
        for option in choices {
            if option.get("group").is_some() || option.get("options").is_some() {
                return None;
            }
            let value = text(&option["value"]).ok()?;
            if !seen.insert(value) {
                return None;
            }
            values.push(value.to_owned());
        }
    }
    seen.contains(selected).then(|| Models {
        selected: selected.to_owned(),
        values,
    })
}
