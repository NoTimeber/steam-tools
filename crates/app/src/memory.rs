//! 本进程占用的内存。

#[derive(Debug, Clone, Copy)]
pub struct Usage {
    /// 工作集(任务管理器「详细信息」里的“工作集(内存)”)
    pub working_set: usize,
    /// 专用内存(提交大小)
    pub private: usize,
}

#[cfg(windows)]
pub fn usage() -> Option<Usage> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX { cb: size, ..Default::default() };
    // SAFETY: 指针指向有效的本地结构,cb 是它的大小;GetCurrentProcess 返回伪句柄,不用关闭
    let ok = unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), size)
    };
    (ok != 0).then_some(Usage { working_set: counters.WorkingSetSize, private: counters.PrivateUsage })
}

#[cfg(not(windows))]
pub fn usage() -> Option<Usage> {
    None
}

pub fn megabytes(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}
