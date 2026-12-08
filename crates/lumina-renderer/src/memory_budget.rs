use std::mem::size_of;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::{GetSystemInfo, GetSystemTimeAsFileTime, SYSTEM_INFO};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

pub struct MemoryBudgetMonitor {
    last_sys_time: u64,
    last_proc_time: u64,
    cpu_cores: u32,
}

impl MemoryBudgetMonitor {
    pub fn new() -> Self {
        unsafe {
            let mut si = SYSTEM_INFO::default();
            GetSystemInfo(&mut si);
            let cores = si.dwNumberOfProcessors.max(1);
            let sys_now = ft_to_u64(GetSystemTimeAsFileTime());
            let mut fc = FILETIME::default();
            let mut fe = FILETIME::default();
            let mut fk = FILETIME::default();
            let mut fu = FILETIME::default();
            let _ = GetProcessTimes(GetCurrentProcess(), &mut fc, &mut fe, &mut fk, &mut fu);
            Self {
                last_sys_time: sys_now,
                last_proc_time: ft_to_u64(fk) + ft_to_u64(fu),
                cpu_cores: cores,
            }
        }
    }

    pub fn query_ram_mb(&self) -> f64 {
        unsafe {
            let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
            if GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut pmc as *mut _ as *mut _,
                size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
            .is_ok()
            {
                return pmc.PrivateUsage as f64 / (1024.0 * 1024.0);
            }
            0.0
        }
    }

    pub fn query_cpu_percent(&mut self) -> f64 {
        unsafe {
            let sys_now = ft_to_u64(GetSystemTimeAsFileTime());
            let mut fc = FILETIME::default();
            let mut fe = FILETIME::default();
            let mut fk = FILETIME::default();
            let mut fu = FILETIME::default();
            let _ = GetProcessTimes(GetCurrentProcess(), &mut fc, &mut fe, &mut fk, &mut fu);
            let proc_now = ft_to_u64(fk) + ft_to_u64(fu);

            let sys_delta = sys_now.saturating_sub(self.last_sys_time);
            let proc_delta = proc_now.saturating_sub(self.last_proc_time);
            self.last_sys_time = sys_now;
            self.last_proc_time = proc_now;

            if sys_delta == 0 {
                return 0.0;
            }
            ((proc_delta as f64 / sys_delta as f64) * 100.0 / self.cpu_cores as f64).clamp(0.0, 100.0)
        }
    }

    pub fn is_over_soft_budget(&self, soft_budget_mb: f64) -> bool {
        self.query_ram_mb() > soft_budget_mb
    }

    pub fn is_near_hard_ceiling(&self) -> bool {
        self.query_ram_mb() > 3584.0
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}
