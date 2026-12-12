use super::{CursorHarness, Result, ServiceHost};
use std::path::Path;

impl ServiceHost {
    /// Evaluate the saved package against the extracted build, never the running
    /// service's installation or an unapplied workspace.
    pub(in crate::local_app) async fn check_update_package(
        &self,
        app: &Path,
    ) -> Result<serde_json::Value> {
        let (_, catalog) = self
            .preflight_package(app, &self.selected()?.sources)
            .await?;
        Ok(catalog)
    }
}

impl CursorHarness {
    /// Both normal updates and journal recovery need a new process initialized
    /// with the installed build's metadata, even if the sources did not change.
    pub(in crate::local_app) async fn restart_update_package(&self) -> Result<()> {
        self.service().stop().await?;
        self.inner.native.reload_adapter()?;
        self.start_package().await
    }
}
