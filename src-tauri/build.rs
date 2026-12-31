fn main() {
  tauri_build::build();
  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
    println!("cargo:rerun-if-changed=src/notifications.m");
    cc::Build::new()
      .file("src/notifications.m")
      .flag("-fobjc-arc")
      .flag("-fblocks")
      .compile("macdrop_notifications");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,UserNotifications");
  }
  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
    && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
  {
    println!("cargo:rustc-link-search=native={}", std::env::var("OUT_DIR").unwrap());
  }
}
