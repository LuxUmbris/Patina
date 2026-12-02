use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=PATINA_LLD_LIB_DIR");
    let Ok(directory) = env::var("PATINA_LLD_LIB_DIR") else {
        return;
    };

    println!("cargo:rustc-link-search=native={directory}");
    for library in [
        "lldDriver",
        "lldCommon",
        "lldELF",
        "lldCOFF",
        "lldMinGW",
        "lldMachO",
        "lldWasm",
    ] {
        println!("cargo:rustc-link-lib=static={library}");
    }
}
