//! Generates the tonic/prost code for proto/engine.proto at build time.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto = "../../../proto/engine.proto";
    let include = "../../../proto";
    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        // Secret-bearing message: Debug is hand-written in src/credentials.rs.
        .skip_debug([".makerbook.engine.v1.SetExchangeCredentialsRequest"])
        .compile_protos(&[proto], &[include])?;
    println!("cargo:rerun-if-changed={proto}");
    Ok(())
}
