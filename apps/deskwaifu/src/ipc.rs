use deskwaifu_os::ipc_client::{self, RequestError};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::time::Duration;

pub use ipc_client::{ConnectionGuard, Endpoint};

const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
pub struct PanelTabs {
    pub tabs: Vec<PanelTab>,
}

#[derive(Deserialize)]
pub struct PanelTab {
    pub plugin: String,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub sections: Vec<PanelSection>,
    pub query: Option<PanelQuery>,
}

#[derive(Deserialize)]
pub struct PanelQuery {
    pub args: Vec<String>,
    pub input_placeholder: Option<String>,
}

impl PanelQuery {
    pub fn request_args(&self, input: &str) -> Vec<String> {
        let mut args = self.args.clone();
        if self.input_placeholder.is_some() && !input.is_empty() {
            args.push(input.to_owned());
        }
        args
    }
}

#[derive(Deserialize)]
pub struct PanelView {
    pub sections: Vec<PanelSection>,
    pub completion_query: Option<Vec<String>>,
    pub edit: Option<PanelEdit>,
    #[serde(default, deserialize_with = "crate::bindings::deserialize")]
    pub bindings: Vec<crate::bindings::PanelBinding>,
}

#[derive(Clone, Deserialize)]
pub struct PanelEdit {
    pub begin: Vec<String>,
    pub update: Vec<String>,
    pub apply: Vec<String>,
    pub cancel: Vec<String>,
    pub fields: Vec<EditField>,
    pub optional_start: Option<usize>,
}

#[derive(Clone, Deserialize)]
pub struct EditField {
    pub id: String,
    pub label: String,
    pub value: String,
}

impl PanelEdit {
    pub fn update_args(&self, values: Vec<String>) -> Vec<String> {
        let mut args = self.update.clone();
        let mut values = values;
        if let Some(index) = self.optional_start
            && values
                .get(index..)
                .is_some_and(|tail| tail.iter().all(String::is_empty))
        {
            values.truncate(index);
        }
        args.extend(values);
        args
    }
}

#[derive(Deserialize)]
pub struct PanelSection {
    pub title: String,
    #[serde(default)]
    pub actions: Vec<PanelAction>,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub cycle: bool,
}

impl PanelSection {
    pub fn cycle_action(&self, reverse: bool) -> Option<&PanelAction> {
        if !self.cycle || self.actions.is_empty() {
            return None;
        }
        let count = self.actions.len();
        let selected = self.actions.iter().position(|action| action.selected);
        let index = match (selected, reverse) {
            (Some(index), false) => (index + 1) % count,
            (Some(index), true) => (index + count - 1) % count,
            (None, false) => 0,
            (None, true) => count - 1,
        };
        self.actions.get(index)
    }
}

#[derive(Deserialize)]
pub struct PanelAction {
    pub label: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub selected: bool,
}

#[derive(Deserialize)]
pub struct AcceptedOperation {
    pub accepted_operation_id: u64,
}

#[derive(Deserialize)]
pub struct OperationStatus {
    pub snapshot: OperationSnapshot,
}

#[derive(Deserialize)]
pub struct OperationSnapshot {
    pub completed: Vec<Operation>,
}

#[derive(Deserialize)]
pub struct Operation {
    pub id: u64,
    pub error: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Envelope {
    Ok { output: String },
    Error { error: String },
}

pub fn json_command<T: DeserializeOwned>(
    endpoint: &Endpoint,
    payload: &[String],
) -> Result<T, String> {
    let output = command(endpoint, payload)?;
    serde_json::from_str(&output).map_err(|error| format!("插件响应无效：{error}"))
}

pub fn command(endpoint: &Endpoint, payload: &[String]) -> Result<String, String> {
    Connection::connect(endpoint)?
        .command(payload)
        .map_err(|error| error.to_string())
}

#[derive(Debug)]
pub enum CommandError {
    Rejected(String),
    Connection(String),
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(message) | Self::Connection(message) => f.write_str(message),
        }
    }
}

pub struct Connection {
    endpoint: Endpoint,
    client: ipc_client::Connection,
}

impl Connection {
    pub fn connect(endpoint: &Endpoint) -> Result<Self, String> {
        let client = endpoint
            .connect(TIMEOUT)
            .map_err(|error| format!("IPC ({endpoint})：{error}"))?;
        Ok(Self {
            endpoint: endpoint.clone(),
            client,
        })
    }

    pub fn guard(&self) -> Result<ConnectionGuard, String> {
        self.client.guard().map_err(|error| error.to_string())
    }

    pub fn command(&mut self, payload: &[String]) -> Result<String, CommandError> {
        let envelope = self.client.request(payload).map_err(|error| match error {
            RequestError::Encode(error) => CommandError::Rejected(error.to_string()),
            RequestError::RequestTooLarge => CommandError::Rejected("IPC 请求超过 64 KiB".into()),
            RequestError::Io(error) => {
                CommandError::Connection(format!("IPC ({})：{error}", self.endpoint))
            }
            RequestError::InvalidFrame => {
                CommandError::Connection("IPC 响应超长或缺少换行符".into())
            }
            RequestError::Decode(error) => {
                CommandError::Connection(format!("IPC 响应无效：{error}"))
            }
        })?;
        match envelope {
            Envelope::Ok { output } => Ok(output),
            Envelope::Error { error } => Err(CommandError::Rejected(error)),
        }
    }
}
