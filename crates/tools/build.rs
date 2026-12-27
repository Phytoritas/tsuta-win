//! Puts the icon, the version and the manifest into the program.

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
      <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut resource = winresource::WindowsResource::new();
    for (id, name) in [
        ("101", "notepad"),
        ("102", "registry"),
        ("103", "tasks"),
        ("104", "calculator"),
        ("105", "events"),
        ("106", "devices"),
        ("107", "disks"),
        ("108", "player"),
    ] {
        let path = format!("icon/{name}.ico");
        println!("cargo:rerun-if-changed={path}");
        resource.set_icon_with_id(&path, id);
    }
    resource.set_manifest(MANIFEST);
    resource.set("ProductName", "Tsuta Win");
    resource.set("FileDescription", "Tsuta Tools");
    resource.set_language(0x0409);
    resource.set("LegalCopyright", "Copyright (c) 2026 Phytoritas. MIT License.");
    resource.set("OriginalFilename", "tsuta-tools.exe");
    resource.compile().expect("the Windows SDK compiles the resources");
}
