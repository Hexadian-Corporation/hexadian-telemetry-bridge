//! Compiles the vendored schema to a descriptor set and turns `sdk.toml` into constants.

use std::{env, error::Error, fs, path::Path};

use prost::Message;

const PROTO: &str = "sc/game/telemetry/v1/api.proto";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-changed=sdk.toml");
    let out = env::var("OUT_DIR")?;
    let out = Path::new(&out);

    let descriptors = protox::compile([PROTO], ["proto"])?;
    fs::write(out.join("telemetry.bin"), descriptors.encode_to_vec())?;

    let sdk = fs::read_to_string("sdk.toml")?;
    let value = |key: &str| {
        sdk.lines()
            .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
            .map(str::trim)
            .ok_or_else(|| format!("sdk.toml has no `{key}`"))
    };
    fs::write(
        out.join("sdk.rs"),
        format!(
            "/// Tag of the official SDK this schema comes from.\npub const SDK_TAG: &str = {};\n\
             /// Package of the schema.\npub const SCHEMA: &str = {};\n\
             const BUILDS: &[&str] = &{};\n",
            value("tag")?,
            value("schema")?,
            value("builds")?,
        ),
    )?;
    Ok(())
}
