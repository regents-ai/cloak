//! Offline comparison for the same public screenshots, recordings and queries as public-corpus.py.
use cloak_core::rag::LocalFolderRagIndex;
use cloak_platform::local_media::decode_and_ocr_image;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap, error::Error, fs, path::Path, process::Command, sync::atomic::AtomicBool,
};

#[derive(Deserialize)]
struct Source {
    category: String,
    name: String,
}

fn extract(file: &Path, dictate: &Path) -> Result<String, Box<dyn Error>> {
    if file.extension().is_some_and(|ext| ext == "wav") {
        let result = Command::new(dictate)
            .arg("--wav-if-authorized")
            .arg(file)
            .output()?;
        if !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr)
                .trim()
                .to_owned()
                .into());
        }
        return Ok(String::from_utf8(result.stdout)?.trim().to_owned());
    }
    let image = decode_and_ocr_image("png", &fs::read(file)?, false, &AtomicBool::new(false))?;
    Ok(image.ocr_text.unwrap_or_default())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [work, dictate] = args.as_slice() else {
        return Err("Expected corpus directory and path to cloak-dictate.".into());
    };
    let work = Path::new(work);
    let sources: Vec<Source> = serde_json::from_slice(include_bytes!(
        "../../../../media-worker/qualification/manifest.json"
    ))?;
    let groups: BTreeMap<String, BTreeMap<String, Option<String>>> = serde_json::from_slice(
        include_bytes!("../../../../media-worker/qualification/preregister.json"),
    )?;
    let questions: BTreeMap<_, _> = groups.into_values().flatten().collect();
    let text = tempfile::tempdir()?;
    let mut extracted = BTreeMap::new();
    for source in &sources {
        let name = &source.name;
        let item = match extract(&work.join("sources").join(name), Path::new(dictate)) {
            Ok(content) => {
                if !content.is_empty() {
                    fs::write(text.path().join(format!("{name}.txt")), &content)?;
                }
                json!({"text": content})
            }
            Err(e) => json!({"error": e.to_string()}),
        };
        extracted.insert(name, item);
    }
    let mut index = LocalFolderRagIndex::in_memory()?;
    index.add_and_index_folder(text.path())?;
    let mut results = Vec::new();
    for (group, query) in questions {
        let Some(query) = query else { continue };
        let mut matches = Vec::new();
        for hit in index.search(&query, 1000)? {
            if let Some(name) = hit.relative_path.strip_suffix(".txt")
                && !matches.iter().any(|s| s == name)
            {
                matches.push(name.to_owned());
            }
        }
        let rank = matches
            .iter()
            .position(|name| {
                sources
                    .iter()
                    .any(|s| s.category == group && s.name == *name)
            })
            .map(|i| i + 1);
        results.push(json!({"group": group, "query": query, "rank": rank, "matches": matches}));
    }
    // The on-device helper reports success per file, not a list of installed speech assets.
    let report = json!({"installedSpeechLocales": null, "speechLocale": null, "extracted": extracted, "results": results});
    fs::write(
        work.join("text-results.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(())
}
