//! Separately authorized, session-scoped receipt lookup over the opt-in HTTP
//! adapter. The transport only checks the exact live session and project and
//! delegates ledger access to `ExtensionControl::ReceiptRead`.

use std::sync::Arc;

use nxa_extensions::control::{
    ControlError, ExtensionControl, Operation, OperationCorrelation, OperationScope,
    ReceiptInspection, ReceiptRead, ReconcileOutcome,
};
use serde_json::{Map, Value};

use super::extension_error;
use crate::http;
use crate::server::{Server, body_json, error_response, json_response};

impl Server {
    pub(super) fn extension_receipt(
        &self,
        control: &Arc<ExtensionControl>,
        grant: &str,
        installation: &str,
        session: &str,
        generation: &str,
        operation: &str,
    ) -> http::Response {
        let Some(generation) = parse_generation(generation) else {
            return error_response(400, "invalid extension request");
        };

        let view = match control.discover(grant, installation) {
            Ok(view) => view,
            Err(error) => return extension_error(error),
        };
        let scoped =
            match control.authorize_session(grant, installation, Operation::ReceiptRead, session) {
                Ok(scoped) => scoped,
                Err(error) => return extension_error(error),
            };
        let Some(entry) = self.session(session) else {
            return extension_error(ControlError::Forbidden);
        };
        if !Self::extension_owned(&entry, grant)
            || entry.project.as_deref() != Some(view.project.as_str())
        {
            return extension_error(ControlError::Forbidden);
        }
        let target = OperationScope {
            principal: view.principal.clone(),
            installation: installation.to_owned(),
            generation,
        };
        let read = match scoped.read_receipt(&target, operation) {
            Ok(read) => read,
            Err(error) => return extension_error(error),
        };
        let body = receipt_body(read);

        // Disclose only after rechecking the exact live session instance and
        // the reader's live grant immediately before constructing the reply.
        let live = self.session(session).is_some_and(|current| {
            Arc::ptr_eq(&current, &entry)
                && Self::extension_owned(&current, grant)
                && current.project.as_deref() == Some(view.project.as_str())
        });
        if !live {
            return extension_error(ControlError::Forbidden);
        }
        if let Err(error) = scoped.recheck() {
            return extension_error(error);
        }
        json_response(200, body_json(body))
    }
}

fn parse_generation(value: &str) -> Option<u64> {
    if value.is_empty()
        || value.len() > 20
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let generation = value.parse::<u64>().ok()?;
    (generation > 0).then_some(generation)
}

fn receipt_body(read: ReceiptRead) -> Value {
    let mut body = Map::new();
    match read.state {
        ReceiptInspection::Pending => {
            body.insert("state".into(), Value::String("pending".into()));
        }
        ReceiptInspection::Finished { status } => {
            body.insert("state".into(), Value::String("finished".into()));
            body.insert("status".into(), Value::from(status));
        }
        ReceiptInspection::Interrupted => {
            body.insert("state".into(), Value::String("interrupted".into()));
        }
        ReceiptInspection::Reconciled { outcome } => {
            body.insert("state".into(), Value::String("reconciled".into()));
            body.insert(
                "outcome".into(),
                Value::String(outcome_name(outcome).into()),
            );
        }
        ReceiptInspection::Expired => {
            body.insert("state".into(), Value::String("expired".into()));
        }
    }
    if let Some(correlation) = read.correlation {
        body.insert("correlation".into(), correlation_json(&correlation));
    }
    Value::Object(body)
}

fn outcome_name(outcome: ReconcileOutcome) -> &'static str {
    match outcome {
        ReconcileOutcome::NoEffect => "no_effect",
        ReconcileOutcome::ObservedEffect => "observed_effect",
        ReconcileOutcome::Unknown => "unknown",
    }
}

fn correlation_json(correlation: &OperationCorrelation) -> Value {
    let mut value = Map::new();
    if let Some(session) = &correlation.session {
        value.insert("session".into(), Value::String(session.clone()));
    }
    if let Some(run) = &correlation.run {
        value.insert("run".into(), Value::String(run.clone()));
    }
    Value::Object(value)
}
