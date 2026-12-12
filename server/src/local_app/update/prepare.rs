//! Downloads and checks an update without changing the installed Cursor.
use super::super::NativeAgent;
use super::*;

pub(super) enum PreflightError {
    VersionMismatch(Error),
    Other(Error),
}
impl PreflightError {
    fn into_error(self) -> Error {
        match self {
            Self::VersionMismatch(error) | Self::Other(error) => error,
        }
    }
}
impl From<Error> for PreflightError {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}
impl From<std::io::Error> for PreflightError {
    fn from(error: std::io::Error) -> Self {
        Self::Other(error.into())
    }
}

async fn remove_cached_installer(installer: &Path) -> Result<()> {
    match tokio::fs::remove_file(installer).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(super) async fn resolve_preflight<FDownload, FutDownload, FPreflight, FutPreflight>(
    installer: &Path,
    reused_sha256: Option<String>,
    mut download: FDownload,
    mut preflight: FPreflight,
) -> Result<(String, NativeCheck)>
where
    FDownload: FnMut() -> FutDownload,
    FutDownload: std::future::Future<Output = Result<String>>,
    FPreflight: FnMut() -> FutPreflight,
    FutPreflight: std::future::Future<Output = std::result::Result<NativeCheck, PreflightError>>,
{
    if let Some(sha256) = reused_sha256 {
        match preflight().await {
            Ok(check) => return Ok((sha256, check)),
            Err(PreflightError::VersionMismatch(_)) => {
                // Invalidate a cached signed package whose embedded version no longer matches
                // the advertised release, then re-download once.
                remove_cached_installer(installer).await?;
            }
            Err(PreflightError::Other(error)) => return Err(error),
        }
    }
    let sha256 = download().await?;
    match preflight().await {
        Ok(check) => Ok((sha256, check)),
        Err(PreflightError::VersionMismatch(error)) => {
            remove_cached_installer(installer).await?;
            Err(error)
        }
        Err(PreflightError::Other(error)) => Err(error),
    }
}

impl CursorHarness {
    pub(super) async fn prepare_cursor_update(&self, cancel: CancellationToken) -> Result<()> {
        let runtime = &self.inner.update;
        // Updates use the next start's snapshot. A live session keeps its
        // current adapter and process throughout preparation.
        let native = self.inner.native.staged()?;
        let current = package::Product::read(native.app_path())?;
        let release = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            r = package::latest(&self.inner.store, &current, &native) => r?,
        };
        let Some(release) = release else {
            runtime.phase(Phase::UpToDate);
            return Ok(());
        };
        self.prepare_release(&native, release, cancel).await
    }

    pub(super) async fn prepare_release(
        &self,
        native: &NativeAgent,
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
                    && prepared.patch_revision == native.patch_revision()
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
        let reused_sha256 = if installer.exists() {
            runtime.phase(Phase::Verifying);
            let verified = tokio::select! {
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                result = windows::verify(&runtime.root, &installer) => result,
            };
            match verified.and_then(|()| package::checksum(&installer)) {
                Ok(hash) => Some(hash),
                Err(_) => {
                    remove_cached_installer(&installer).await?;
                    None
                }
            }
        } else {
            None
        };
        let (sha256, check) = resolve_preflight(
            &installer,
            reused_sha256,
            || self.download_and_verify_installer(&release, &installer, &cancel),
            || self.preflight_signed_package_checked(native, &installer, &release, cancel.clone()),
        )
        .await?;
        let prepared = Prepared {
            release,
            sha256,
            check,
            patch_revision: native.patch_revision(),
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

    async fn download_and_verify_installer(
        &self,
        release: &package::Release,
        installer: &Path,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let runtime = &self.inner.update;
        {
            let mut p = runtime.progress.write();
            p.phase = Phase::Downloading;
            p.bytes = 0;
            p.total = None;
        }
        let sha256 = package::download(
            &self.inner.store,
            release,
            installer,
            cancel,
            |bytes, total| {
                let mut p = runtime.progress.write();
                p.bytes = bytes;
                p.total = total;
            },
        )
        .await?;
        runtime.phase(Phase::Verifying);
        tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            r = windows::verify(&runtime.root, installer) => r?,
        };
        Ok(sha256)
    }

    pub(super) async fn preflight_signed_package(
        &self,
        native: &NativeAgent,
        installer: &Path,
        release: &package::Release,
        cancel: CancellationToken,
    ) -> Result<NativeCheck> {
        self.preflight_signed_package_checked(native, installer, release, cancel)
            .await
            .map_err(PreflightError::into_error)
    }

    async fn preflight_signed_package_checked(
        &self,
        native: &NativeAgent,
        installer: &Path,
        release: &package::Release,
        cancel: CancellationToken,
    ) -> std::result::Result<NativeCheck, PreflightError> {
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
            return Err(PreflightError::VersionMismatch(Error::Config(format!(
                "Official update advertised Cursor {} but the signed package contains {}",
                release.version, product.version
            ))));
        }
        runtime.phase(Phase::Validating);
        let check = tokio::select! {
            _ = cancel.cancelled() => return Err(PreflightError::Other(Error::Cancelled)),
            result = async {
                let catalog = self.service().check_update_package(native, &app).await?;
                native.check_candidate_with_catalog(&app, catalog).await
            } => result.map_err(|error| {
                Error::Config(format!("Cursor {} native compatibility preflight failed: {error}", product.version))
            })?,
        };
        if check.version != product.version || check.commit != product.commit {
            return Err(PreflightError::Other(Error::Config(
                "Cursor build changed during native preflight".into(),
            )));
        }
        Ok(check)
    }
}
