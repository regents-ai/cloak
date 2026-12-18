//! Translates and validates Cloak's shared `shaders/*.wgsl` modules into
//! Apple Silicon Metal Shading Language (`.metal`) via Rust `naga`.
use naga::{
    back::msl,
    front::wgsl,
    valid::{Capabilities, ValidationFlags, Validator},
    ResourceBinding,
};
use std::{collections::BTreeMap, env, fs, path::PathBuf, process};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: naga-shader-gen <input.wgsl> <output.metal>");
        process::exit(2);
    }
    let input = PathBuf::from(&args[0]);
    let output = PathBuf::from(&args[1]);
    let src = fs::read_to_string(&input).unwrap_or_else(|e| {
        eprintln!("error: cannot read {}: {e}", input.display());
        process::exit(1);
    });

    let module = wgsl::parse_str(&src).unwrap_or_else(|e| {
        eprintln!("WGSL parse error in {}:\n{}", input.display(), e.emit_to_string(&src));
        process::exit(1);
    });

    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap_or_else(|e| {
            eprintln!("WGSL validation error in {}:\n{}", input.display(), e.emit_to_string(&src));
            process::exit(1);
        });

    let mut binding_map = BTreeMap::new();
    binding_map.insert(
        ResourceBinding { group: 0, binding: 0 },
        msl::BindTarget { buffer: Some(0), ..Default::default() },
    );

    let mut entry_options = msl::Options {
        lang_version: (2, 4),
        fake_missing_bindings: false,
        ..Default::default()
    };
    let pipeline_options = msl::PipelineOptions::default();
    for ep in &module.entry_points {
        entry_options.per_entry_point_map.insert(
            ep.name.clone(),
            msl::EntryPointResources {
                resources: binding_map.clone(),
                ..Default::default()
            },
        );
    }

    let (msl_source, _translation_info) =
        msl::write_string(&module, &info, &entry_options, &pipeline_options).unwrap_or_else(|e| {
            eprintln!("MSL translation error for {}: {e}", input.display());
            process::exit(1);
        });

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).ok();
    }
    fs::write(&output, msl_source).unwrap_or_else(|e| {
        eprintln!("error: cannot write {}: {e}", output.display());
        process::exit(1);
    });
}
