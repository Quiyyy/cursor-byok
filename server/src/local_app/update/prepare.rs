//! Downloads and checks an update without changing the installed Cursor.
use super::*;
impl CursorHarness {
    pub(super) async fn prepare_cursor_update(&self, cancel: CancellationToken) -> Result<()> {
        let runtime = &self.inner.update;
        let current = package::Product::read(self.inner.native.app_path())?;
        let release = tokio::select! {_=cancel.cancelled()=>return Err(Error::Cancelled),r=package::latest(&self.inner.store,&current)=>r?};
        let Some(release) = release else {
            runtime.phase(Phase::UpToDate);
            return Ok(());
        };
        self.prepare_release(release, cancel).await
    }

    pub(super) async fn prepare_release(
        &self,
        release: package::Release,
        cancel: CancellationToken,
    ) -> Result<()> {
        let runtime = &self.inner.update;
        release.validate()?;
        let directory = runtime.package_dir(&release);
        tokio::fs::create_dir_all(&directory).await?;
        let installer = directory.join("installer.exe");
        if let Ok(bytes) = tokio::fs::read(directory.join("ready.json")).await {
            if let Ok(prepared) = serde_json::from_slice::<Prepared>(&bytes) {
                if prepared.validate().is_ok()
                    && prepared.release.version == release.version
                    && prepared.release.url == release.url
                    && prepared.patch_revision == NativeAgent::patch_revision()
                    && prepared.check.capabilities.is_some()
                    && package::checksum(&installer).is_ok_and(|hash| hash == prepared.sha256)
                {
                    runtime.phase(Phase::Verifying);
                    tokio::select! {_=cancel.cancelled()=>return Err(Error::Cancelled),r=windows::verify(&runtime.root,&installer)=>r?};
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let mut p = runtime.progress.write();
                    p.prepared = Some(prepared);
                    p.phase = Phase::Ready;
                    return Ok(());
                }
            }
        }
        let sha256 = if installer.exists() {
            runtime.phase(Phase::Verifying);
            let verified = tokio::select! {
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                result = windows::verify(&runtime.root, &installer) => result,
            };
            match verified.and_then(|()| package::checksum(&installer)) {
                Ok(hash) => Some(hash),
                Err(_) => {
                    tokio::fs::remove_file(&installer).await?;
                    None
                }
            }
        } else {
            None
        };
        let sha256 = match sha256 {
            Some(hash) => hash,
            None => {
                runtime.phase(Phase::Downloading);
                let hash = package::download(
                    &self.inner.store,
                    &release,
                    &installer,
                    &cancel,
                    |bytes, total| {
                        let mut p = runtime.progress.write();
                        p.bytes = bytes;
                        p.total = total;
                    },
                )
                .await?;
                runtime.phase(Phase::Verifying);
                tokio::select! {_=cancel.cancelled()=>return Err(Error::Cancelled),r=windows::verify(&runtime.root,&installer)=>r?};
                hash
            }
        };
        let check = self
            .preflight_signed_package(&installer, &release, cancel.clone())
            .await?;
        let prepared = Prepared {
            release,
            sha256,
            check,
            patch_revision: NativeAgent::patch_revision(),
        };
        prepared.validate()?;
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        atomic_json(&directory.join("ready.json"), &prepared)?;
        let mut p = runtime.progress.write();
        p.prepared = Some(prepared);
        p.phase = Phase::Ready;
        Ok(())
    }

    pub(super) async fn preflight_signed_package(
        &self,
        installer: &Path,
        release: &package::Release,
        cancel: CancellationToken,
    ) -> Result<NativeCheck> {
        let runtime = &self.inner.update;
        runtime.phase(Phase::Extracting);
        // Retain only the signed installer and its check report after preflight.
        let destination = tempfile::Builder::new()
            .prefix("stage-")
            .tempdir_in(&runtime.root)?;
        let installer = installer.to_path_buf();
        let cancel_extract = cancel.clone();
        let (_stage, app) = tokio::task::spawn_blocking(move || -> Result<_> {
            let app = package::extract(&installer, &destination, &cancel_extract)?;
            Ok((destination, app))
        })
        .await
        .map_err(|e| Error::Config(format!("Cursor extraction failed: {e}")))??;
        let product = package::Product::read(&app)?;
        if product.version != release.version {
            return Err(Error::Config(format!(
                "Official update advertised Cursor {} but the signed package contains {}",
                release.version, product.version
            )));
        }
        runtime.phase(Phase::Validating);
        let check = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            result = self.inner.native.check_candidate(&app) => result.map_err(|error| {
                Error::Config(format!("Cursor {} native compatibility preflight failed: {error}", product.version))
            })?,
        };
        if check.version != product.version || check.commit != product.commit {
            return Err(Error::Config(
                "Cursor build changed during native preflight".into(),
            ));
        }
        Ok(check)
    }
}
