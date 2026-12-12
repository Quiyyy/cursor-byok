use super::{CursorHarness, Error, NativeAgent, Result, Selection, ServiceHost, Sources};
use std::path::Path;

impl Selection {
    pub(super) fn runtime_sources(&self, native: &NativeAgent) -> Sources {
        let mut sources = self.sources.clone();
        if self.plan.needs_installation() && !sources.contains_key("cursor-adapter.mjs") {
            for (name, source) in native.service_adapter_sources() {
                sources.entry(name).or_insert(source);
            }
        }
        sources
    }
}

impl ServiceHost {
    /// Evaluate the saved package against the extracted build, never the running
    /// service's installation or an unapplied workspace.
    pub(in crate::local_app) async fn check_update_package(
        &self,
        native: &NativeAgent,
        app: &Path,
    ) -> Result<Option<serde_json::Value>> {
        let selected = self.selected()?;
        let sources = selected.runtime_sources(native);
        let (plan, _, catalog) = self.preflight_package(app, &sources).await?;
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
