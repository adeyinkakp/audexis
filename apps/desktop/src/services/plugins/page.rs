use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PageNode {
    Column {
        children: Vec<PageNode>,
    },
    Row {
        children: Vec<PageNode>,
    },
    Text {
        text: String,
    },
    Input {
        name: String,
        #[serde(default)]
        placeholder: String,
        submit: Option<String>,
    },
    Button {
        label: String,
        action: String,
    },
    Results,
}

impl PageNode {
    pub fn inputs(&self, names: &mut Vec<String>) {
        match self {
            Self::Column { children } | Self::Row { children } => {
                for child in children {
                    child.inputs(names);
                }
            }
            Self::Input { name, .. } => names.push(name.clone()),
            _ => (),
        }
    }
}

pub struct PageEvent {
    pub action: String,
    pub values: BTreeMap<String, String>,
}
