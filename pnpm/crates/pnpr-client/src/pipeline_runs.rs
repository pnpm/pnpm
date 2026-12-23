//! Recording `pnpm pipeline` runs on a pnpr server.

use super::{
    PnprClient,
    PnprClientError,
};
use reqwest::Client;
use serde::Serialize;

/// One `pnpm pipeline` run as `PUT /-/pnpr/v0/pipeline/runs` carries it:
/// the workspace and run identifiers plus the run's summary document and
/// event stream, verbatim.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishPipelineRunRequest {
    /// The organization the run is recorded under.
    pub org: String,
    pub workspace: String,
    pub run_id: String,
    pub summary: serde_json::Value,
    pub events: Vec<serde_json::Value>,
}

impl PnprClient {
    /// Record one `pnpm pipeline` run on the server. The document is
    /// stored verbatim; a server without the pipeline surface answers 404.
    pub async fn publish_pipeline_run(
        &self,
        request: &PublishPipelineRunRequest,
        authorization: Option<&str>,
    ) -> Result<(), PnprClientError> {
        if authorization.is_some() && !pnpm_network::is_url_secure_for_credentials(&self.base_url) {
            return Err(PnprClientError::Protocol(
                "pipeline report credentials require HTTPS or a loopback server".to_string(),
            ));
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut put = http
            .put(format!("{}-/pnpr/v0/pipeline/runs", self.base_url))
            .timeout(self.artifact_request_timeout)
            .json(request);
        if let Some(authorization) = authorization {
            put = put.header("authorization", authorization);
        }
        let response = put.send().await.map_err(reqwest::Error::without_url)?;
        let status = response.status();
        if !status.is_success() {
            // Server error bodies can echo credentials from the request.
            let message = format!("PUT /-/pnpr/v0/pipeline/runs returned {status}");
            return Err(PnprClientError::server(message));
        }
        Ok(())
    }
}
