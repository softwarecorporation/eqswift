use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-eqswift"));
    command.current_dir(root()).arg("eqswift");
    command
}

fn success(command: &mut Command) -> Output {
    let output = command.output().expect("command should execute");
    assert!(
        output.status.success(),
        "{command:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn plain_crate() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::create_dir(dir.join("src")).unwrap();
    std::fs::copy(root().join("Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "plain-bridge"
version = "0.0.0"
edition = "2021"
[workspace]
[features]
extra = []
[dependencies]
eqswift = {{ path = {:?} }}
"#,
            root().join("eq-swift")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"eqswift::setup!();

mod deps {}

#[derive(eqswift::Record)]
pub struct Point { pub x: i32, pub y: i32 }

#[derive(eqswift::Object)]
pub struct Counter(Point);

#[eqswift::export]
impl Counter {
    #[uniffi::constructor]
    pub fn new(start: Point) -> Self { Self(start) }
    pub fn sum(&self) -> i32 { self.0.x + self.0.y }
}

#[derive(Debug, eqswift::Error)]
pub enum MathError { DivideByZero }
impl std::fmt::Display for MathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("divide by zero")
    }
}

#[eqswift::export]
pub fn divide(a: i32, b: i32) -> Result<i32, MathError> {
    if b == 0 { Err(MathError::DivideByZero) } else { Ok(a / b) }
}

#[cfg(feature = "extra")]
pub mod extra {
    #[derive(eqswift::Enum)]
    pub enum Choice { Yes, No }

    #[eqswift::export]
    pub fn extra_export() -> Choice { Choice::Yes }
}
"#,
    )
    .unwrap();
    temp
}

#[test]
fn zero_config_uses_only_active_uniffi_dependencies() {
    let temp = plain_crate();
    let manifest = temp.path().join("Cargo.toml");
    let base = std::fs::read_to_string(&manifest).unwrap();
    let check = |dependencies: &str, args: &[&str]| {
        std::fs::write(&manifest, format!("{base}{dependencies}")).unwrap();
        success(
            Command::new("cargo")
                .current_dir(temp.path())
                .arg("check")
                .args(args),
        );
    };
    let renamed = r#"uniffi_alias = { package = "uniffi", version = "=0.32.1" }"#;
    check(renamed, &["--lib", "--features", "extra"]);
    let lib = temp.path().join("src/lib.rs");
    let original = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(
        &lib,
        original.replace(
            "eqswift::setup!();",
            "extern crate uniffi_alias as uniffi;\neqswift::setup!(existing_uniffi);",
        ),
    )
    .unwrap();
    check(renamed, &["--lib"]);
    std::fs::write(lib, original).unwrap();
    let optional = r#"uniffi = { version = "=0.32.1", optional = true }"#;
    check(optional, &["--lib"]);
    check(optional, &["--lib", "--features", "uniffi"]);
    let conditional = r#"[target.'cfg(any())'.dependencies]
uniffi = "=0.32.1"
[target.wasm32-unknown-unknown.dependencies]
uniffi = "=0.32.1"
[dev-dependencies]
uniffi = "=0.32.1"
"#;
    check(conditional, &["--lib"]);
    check(conditional, &["--tests"]);
    check(
        "[target.'cfg(all())'.dependencies]\nuniffi = \"=0.32.1\"",
        &["--lib"],
    );
}

#[test]
fn zero_config_preserves_workspace_selection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\nmembers = ['api', 'helper', 'app']\nresolver = '2'\n",
    )
    .unwrap();
    let member = |name: &str, target: &str| {
        let path = dir.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("lib.rs"), "").unwrap();
        std::fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.0.0'\nedition = '2021'\n{target}\npath = 'lib.rs'\n"),
        )
        .unwrap();
    };
    member("api", "[lib]\ncrate-type = ['cdylib']");
    member("helper", "[lib]");
    member("app", "[[example]]\nname = 'demo'\ncrate-type = ['cdylib']");
    let fails = |args: &[&str], expected: &str| {
        let output = cli()
            .current_dir(dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{error}"
        );
    };
    // Explicit FFI libraries still take precedence and `swift` must not build them.
    fails(&["swift"], "compiled library not found");
    fails(
        &["swift", "--package", "app"],
        "needs a Rust library target",
    );
    #[cfg(target_os = "macos")]
    fails(
        &["package", "--targets", "aarch64-apple-darwin"],
        "include \"staticlib\"",
    );
    member("api", "[lib]\ncrate-type = ['rlib']");
    fails(&["swift"], "select a library with --package");
}

#[test]
fn zero_config_build_and_swift() {
    let temp = plain_crate();
    let dir = temp.path();
    let out = dir.join("bindings");
    let target = dir.join("target");
    let host = success(Command::new("rustc").args(["--print", "host-tuple"]));
    let host = std::str::from_utf8(&host.stdout).unwrap().trim();
    let lib = target.join(host).join("debug");
    std::fs::create_dir(dir.join(".cargo")).unwrap();
    std::fs::write(
        dir.join(".cargo/config.toml"),
        format!("[build]\ntarget = '{host}'\n"),
    )
    .unwrap();
    let dylib = lib.join(format!("libplain_bridge{}", std::env::consts::DLL_SUFFIX));
    let archive = lib.join("libplain_bridge.a");
    let manifest = std::fs::read(dir.join("Cargo.toml")).unwrap();
    for (args, library) in [
        (&["swift"][..], &dylib),
        (
            &["build", "--static", "--features", "extra", "--locked"][..],
            &archive,
        ),
    ] {
        let output = success(
            cli()
                .current_dir(dir)
                .env("CARGO_TARGET_DIR", &target)
                .args(args)
                .arg("--out-dir")
                .arg(&out),
        );
        assert!(dylib.is_file() && archive.is_file());
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains(library.file_name().unwrap().to_str().unwrap()));
        let swift = std::fs::read_to_string(out.join("plain_bridge.swift")).unwrap();
        assert!(swift.contains("open class Counter"));
        assert_eq!(
            swift.contains("public func extraExport"),
            args.contains(&"extra")
        );
        assert!(std::fs::read_to_string(out.join("module.modulemap"))
            .unwrap()
            .contains("module plain_bridgeFFI"));
        #[cfg(target_os = "macos")]
        link_swift(dir, &out, library);
        std::fs::remove_file(&dylib).unwrap();
        std::fs::remove_file(&archive).unwrap();
    }
    assert_eq!(manifest, std::fs::read(dir.join("Cargo.toml")).unwrap());
}

#[cfg(target_os = "macos")]
fn link_swift(dir: &Path, out: &Path, library: &Path) {
    let main = dir.join("main.swift");
    let executable = dir.join("Consumer");
    std::fs::write(
        &main,
        r#"let counter = Counter(start: Point(x: 2, y: 3))
print(counter.sum(), try divide(a: 7, b: 2))
do { _ = try divide(a: 1, b: 0) } catch is MathError { print("caught MathError") }
"#,
    )
    .unwrap();
    success(
        Command::new("swiftc")
            .args(["-j", "2", "-gnone", "-I"])
            .arg(out)
            .arg(out.join("plain_bridge.swift"))
            .arg(&main)
            .arg(library)
            .args(["-Xlinker", "-rpath", "-Xlinker"])
            .arg(library.parent().unwrap())
            .arg("-o")
            .arg(&executable),
    );
    let linked = success(Command::new("otool").arg("-L").arg(&executable));
    assert_eq!(
        String::from_utf8_lossy(&linked.stdout).contains("libplain_bridge.dylib"),
        library.ends_with("libplain_bridge.dylib")
    );
    let output = success(&mut Command::new(&executable));
    assert_eq!(output.stdout, b"5 3\ncaught MathError\n");
}

#[cfg(target_os = "macos")]
#[test]
fn zero_config_host_package() {
    let temp = plain_crate();
    let dir = temp.path();
    let host = format!("{}-apple-darwin", std::env::consts::ARCH);
    success(cli().current_dir(dir).args([
        "package",
        "--debug",
        "--targets",
        &host,
        "--name",
        "Bridge",
        "--out-dir",
        "Bridge",
    ]));
    std::fs::write(
        dir.join("Package.swift"),
        r#"// swift-tools-version:5.9
import PackageDescription
let package = Package(
    name: "App", platforms: [.macOS(.v13)],
    dependencies: [.package(path: "Bridge")],
    targets: [.executableTarget(name: "Consumer", dependencies: ["Bridge"])]
)
"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("Sources/Consumer")).unwrap();
    std::fs::write(
        dir.join("Sources/Consumer/main.swift"),
        "import Bridge\nprint(try divide(a: 30, b: 5))\n",
    )
    .unwrap();
    let output = success(Command::new("swift").current_dir(dir).args([
        "run",
        "-j",
        "2",
        "-c",
        "release",
        "-Xswiftc",
        "-gnone",
        "-Xswiftc",
        "-num-threads",
        "-Xswiftc",
        "2",
        "Consumer",
    ]));
    assert_eq!(output.stdout, b"6\n");
}

#[test]
fn downstream_without_bindgen_binary() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("bindings");
    success(
        cli()
            .args([
                "build",
                "--manifest-path",
                "examples/demo/Cargo.toml",
                "--static",
                "--out-dir",
            ])
            .arg(&out),
    );
    let source = std::fs::read_to_string(out.join("eqswift_demo.swift")).unwrap();
    assert!(source.contains("public func greet"));
    assert!(source.contains("open class TaskManager"));
    let map = std::fs::read_to_string(out.join("module.modulemap")).unwrap();
    assert!(map.contains("module eqswift_demoFFI"));
    // A repeat generation must refresh the SPM map, not leave a stale copy.
    std::fs::write(out.join("module.modulemap"), "stale").unwrap();
    success(
        cli()
            .args([
                "swift",
                "--manifest-path",
                "examples/demo/Cargo.toml",
                "--out-dir",
            ])
            .arg(&out),
    );
    assert_eq!(
        map,
        std::fs::read_to_string(out.join("module.modulemap")).unwrap()
    );
}

#[test]
fn features_config_and_custom_library_name() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("src")).unwrap();
    std::fs::write(
        temp.path().join("Cargo.toml"),
        format!(
            r#"
[package]
name = "eqswift-config-test"
version = "0.0.0"
edition = "2021"
[workspace]
[lib]
name = "different_bridge"
crate-type = ["staticlib"]
[features]
default = ["block-build"]
block-build = []
extra = []
[dependencies]
eqswift = {{ path = {:?} }}
uniffi = "=0.32.1"
"#,
            root().join("eq-swift")
        ),
    )
    .unwrap();
    std::fs::write(
        temp.path().join("src/lib.rs"),
        r#"
eqswift::setup!();
#[cfg(feature = "block-build")]
compile_error!("--no-default-features must reach cargo build");
#[cfg(feature = "extra")]
#[eqswift::export]
pub fn feature_export() -> u32 { 73 }
#[cfg(target_os = "ios")]
#[eqswift::export]
pub fn ios_only() -> bool { true }
"#,
    )
    .unwrap();
    std::fs::write(
        temp.path().join("uniffi.toml"),
        "[bindings.swift]\nmodule_name = 'CustomBridge'\nffi_module_name = 'CustomFFI'\n",
    )
    .unwrap();
    let manifest = temp.path().join("Cargo.toml");
    let out = temp.path().join("bindings");
    let mut command = cli();
    command
        .args(["build", "--manifest-path"])
        .arg(&manifest)
        .args(["--features", "extra", "--no-default-features", "--out-dir"])
        .arg(&out);
    success(&mut command);
    assert!(std::fs::read_to_string(out.join("CustomBridge.swift"))
        .unwrap()
        .contains("public func featureExport"));
    assert!(std::fs::read_to_string(out.join("module.modulemap"))
        .unwrap()
        .contains("module CustomFFI"));
    #[cfg(target_os = "macos")]
    {
        let packaged = temp.path().join("package");
        let output = cli()
            .args(["package", "--manifest-path"])
            .arg(&manifest)
            .args([
                "--features",
                "extra",
                "--no-default-features",
                "--targets",
                "aarch64-apple-darwin,aarch64-apple-ios",
                "--out-dir",
            ])
            .arg(&packaged)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("exported Swift interface differs"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!packaged.exists(), "a failed package must not be published");
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn apple_packaging_requires_macos() {
    let output = cli().arg("package").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires macOS with full Xcode"));
}

#[cfg(target_os = "macos")]
#[test]
fn xcframework_is_consumable_after_relocation() {
    let temp = tempfile::tempdir().unwrap();
    let built = temp.path().join("built");
    success(
        cli()
            .args([
                "package",
                "--manifest-path",
                "examples/demo/Cargo.toml",
                "--name",
                "DemoKit",
                "--out-dir",
            ])
            .arg(&built),
    );
    let plist = success(
        Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(built.join("Artifacts/DemoKitFFI.xcframework/Info.plist")),
    );
    let plist = String::from_utf8(plist.stdout).unwrap();
    for slice in [
        "ios-arm64",
        "ios-arm64_x86_64-simulator",
        "macos-arm64_x86_64",
    ] {
        assert!(plist.contains(slice), "missing {slice}: {plist}");
    }
    let before = std::fs::read(built.join("Package.swift")).unwrap();
    let output = cli()
        .args([
            "package",
            "--manifest-path",
            "examples/demo/Cargo.toml",
            "--out-dir",
        ])
        .arg(&built)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("already exists"));
    assert_eq!(before, std::fs::read(built.join("Package.swift")).unwrap());

    let relocated = temp.path().join("demo/swift/DemoKit");
    std::fs::create_dir_all(relocated.parent().unwrap()).unwrap();
    std::fs::rename(&built, &relocated).unwrap();
    let consumer = temp.path().join("swift-consumer");
    std::fs::create_dir_all(consumer.join("Sources/Consumer")).unwrap();
    for file in ["Package.swift", "Sources/Consumer/main.swift"] {
        std::fs::copy(
            root().join("examples/swift-consumer").join(file),
            consumer.join(file),
        )
        .unwrap();
    }
    let output = success(
        Command::new("swift")
            .arg("run")
            .arg("--package-path")
            .arg(&consumer)
            .arg("Consumer"),
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("PASS: Swift consumer called Rust"));
    let derived = temp.path().join("DerivedData");
    for destination in ["generic/platform=iOS Simulator", "generic/platform=iOS"] {
        success(
            Command::new("xcodebuild")
                .current_dir(&consumer)
                .args([
                    "-scheme",
                    "EqSwiftConsumer",
                    "-destination",
                    destination,
                    "-derivedDataPath",
                ])
                .arg(&derived)
                .args(["CODE_SIGNING_ALLOWED=NO", "build"]),
        );
    }
    if let Ok(device) = std::env::var("EQSWIFT_TEST_SIMULATOR") {
        let output = success(
            Command::new("xcrun")
                .args(["simctl", "spawn", &device])
                .arg(derived.join("Build/Products/Debug-iphonesimulator/Consumer")),
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("PASS: Swift consumer called Rust")
        );
    }
}
