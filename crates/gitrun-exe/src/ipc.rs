//! Wire protocol for workflow Git*Run requests.
//!
//! Requests cross the local GitRun API socket. The socket transport is only
//! a delivery mechanism: the host service authenticates the peer process as
//! a GitRun-managed runner and GSR authorizes the exact operation.
//! Responses are framed as newline-delimited JSON events so handlers can
//! later stream stdout/stderr without changing the transport.

use crate::{ApiInvocation, ExecutionEvent};
use serde::{Deserialize, Serialize};

pub const DEFAULT_SOCKET_PATH: &str = "/run/gitrun/api.sock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRequest {
    /// Transport metadata is deliberately limited to the invocation itself;
    /// there is no workflow-visible bearer token to steal or replay.
    pub invocation: ApiInvocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireResponse {
    Accepted,
    Error { message: String },
    Event(ExecutionEvent),
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitrun_core::{GitRunApi, GitRunOperation};
    use std::collections::BTreeMap;

    #[test]
    fn wire_request_round_trips() {
        let request = WireRequest {
            invocation: ApiInvocation {
                api: GitRunApi::GitStatusRun,
                operation: GitRunOperation::Status,
                repository: "owner/repo".into(),
                workflow: "ci.yml".into(),
                run_id: Some(1),
                job: "build".into(),
                runner: "runner-1".into(),
                resource: None,
                arguments: BTreeMap::new(),
            },
        };
        let encoded = serde_json::to_string(&request).unwrap();
        let decoded: WireRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn wire_response_acceptance_and_error_variants_round_trip() {
        for response in [
            WireResponse::Accepted,
            WireResponse::Error {
                message: "request denied".into(),
            },
        ] {
            let encoded = serde_json::to_string(&response).unwrap();
            let decoded: WireResponse = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, response);
        }
    }

    #[test]
    fn wire_response_rejects_unknown_variants_and_malformed_json() {
        assert!(serde_json::from_str::<WireResponse>(r#"{"Unknown":{}}"#).is_err());
        assert!(serde_json::from_str::<WireResponse>(r#"{"Error":{"message":"partial"#).is_err());
    }
}
