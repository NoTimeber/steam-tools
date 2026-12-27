//! 交给 Windows 做的小事。

/// 用默认浏览器打开网页。只收 Steam 社区的地址,免得别的东西被当成程序打开。
pub fn open_url(url: &str) {
    if !url.starts_with("https://steamcommunity.com/") {
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (verb, url) = (wide("open"), wide(url));
        // SAFETY: 两个字符串都以 0 结尾,并且活到调用结束;其余参数允许为空
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}
