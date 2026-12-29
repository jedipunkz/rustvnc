fn main() {
    // exe にアイコンと version を埋め込む。
    #[cfg(windows)]
    {
        println!("cargo::rerun-if-changed=../windows/icon.ico");
        winresource::WindowsResource::new()
            .set_icon("../windows/icon.ico")
            .compile()
            .expect("Windows リソースを作れない");
    }
}
