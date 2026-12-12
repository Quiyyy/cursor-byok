use super::{CursorHarness, Error, Result, ServiceHost};
use std::path::Path;

impl ServiceHost {
    /// Evaluate the saved package against the extracted build, never the running
    /// service's installation or an unapplied workspace.
    pub(in crate::local_app) async fn check_update_package(
        &self,
        app: &Path,
    ) -> Result<Option<serde_json::Value>> {
        let selected = self.selected()?;
        let (plan, _, catalog) = self.preflight_package(app, &selected.sources).await?;
        if !plan.needs_installation() || plan != selected.plan {
            return Err(Error::Config(
                "Adapt the package before updating Cursor to a build with a different service plan"
                    .into(),
            ));
        }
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
