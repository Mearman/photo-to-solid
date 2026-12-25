/// Commits.
pub async fn finish(store: &ArtefactStore, manifest: &JobManifest) {
    let _ = store
        .commit_manifest(None, manifest).await;
}
