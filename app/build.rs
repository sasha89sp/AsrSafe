fn main() {
    println!("cargo:rerun-if-changed=../ui");
    println!("cargo:rerun-if-changed=../assets/icons/asrsafe.ico");

    slint_build::compile("../ui/main.slint").expect("Не удалось скомпилировать Slint UI");

    #[cfg(target_os = "windows")]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winres::WindowsResource::new();
            res.set_icon("../assets/icons/asrsafe.ico");
            res.set("ProductName", "AsrSafe");
            res.set("FileDescription", "AsrSafe Portable Backup & Sync");
            res.set("LegalCopyright", "AsrSafe Team");
            res.compile()
                .expect("Не удалось встроить Windows-иконку asrsafe.ico");
        }
    }
}
