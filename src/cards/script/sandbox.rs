//! Starts this program again in a process that can do nothing but calculate.

use crate::AnyResult;
use std::io::{PipeReader, PipeWriter, pipe};
use std::os::windows::io::AsRawHandle;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows::Win32::Security::{FreeSid, PSID, SECURITY_CAPABILITIES};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Owned, PWSTR};

/// For the whole process.
const MEMORY: usize = 64 << 20;
/// Not in the bindings. Leaves out what's open to every app but isn't needed to run.
const ALL_PACKAGES_OPT_OUT: u32 = 1;
const NO_CHILD_PROCESSES: u32 = 1;

/// Stops when this is dropped.
pub struct Sandbox {
    job: Owned<HANDLE>,
    _process: Owned<HANDLE>,
}

impl Sandbox {
    pub fn stop(&self) {
        let _ = unsafe { TerminateJobObject(*self.job, 1) };
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Sid(PSID);
impl Drop for Sid {
    fn drop(&mut self) {
        unsafe { FreeSid(self.0) };
    }
}

/// Windows only starts processes in a container that it knows, and remembers it.
fn container(name: &str) -> windows::core::Result<Sid> {
    let name = HSTRING::from(name);
    let made = unsafe { CreateAppContainerProfile(&name, &name, &name, None) };
    match made {
        Err(error) if error.code() == ERROR_ALREADY_EXISTS.to_hresult() => {
            unsafe { DeriveAppContainerSidFromAppContainerName(&name) }.map(Sid)
        }
        made => made.map(Sid),
    }
}

/// The attributes of a new process. They point to things that have to stay where they are.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> windows::core::Result<Self> {
        let mut size = 0;
        // Only asks for the size, which it calls an error.
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut size) };
        let mut list = Self(vec![0; size.div_ceil(size_of::<usize>())]);
        unsafe { InitializeProcThreadAttributeList(Some(list.raw()), count, None, &mut size) }?;
        Ok(list)
    }

    fn raw(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast())
    }

    unsafe fn set<T: ?Sized>(&mut self, what: u32, value: &T) -> windows::core::Result<()> {
        let (list, size) = (self.raw(), size_of_val(value));
        unsafe { UpdateProcThreadAttribute(list, 0, what as usize, Some((&raw const *value).cast()), size, None, None) }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.raw()) };
    }
}

/// `name` is only for this widget, so that widgets can't reach each other. What's written
/// to the process, and what it answers, are its only way in and out.
pub fn start(name: &str, argument: &str) -> AnyResult<(Sandbox, PipeWriter, PipeReader)> {
    let (their_input, our_output) = pipe()?;
    let (our_input, their_output) = pipe()?;
    let handles = [HANDLE(their_input.as_raw_handle()), HANDLE(their_output.as_raw_handle())];
    let exe = std::env::current_exe()?;
    let windows = std::env::var("SystemRoot")?;
    // Nothing from the user. Windows needs the first, to fill in the folder of the container.
    // It's a list that ends with an empty one.
    let environment = format!("LOCALAPPDATA={windows}\0SystemRoot={windows}\0\0");
    let environment: Vec<u16> = environment.encode_utf16().collect();
    let mut command: Vec<u16> = format!("\"{}\" {argument}\0", exe.display()).encode_utf16().collect();
    unsafe {
        for handle in handles {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
        }
        let job = Owned::new(CreateJobObjectW(None, None)?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = MEMORY;
        let size = size_of_val(&limits) as u32;
        SetInformationJobObject(*job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size)?;
        // Nothing with the windows, clipboard or settings of others.
        let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        SetInformationJobObject(*job, JobObjectBasicUIRestrictions, (&raw const screen).cast(), size_of_val(&screen) as u32)?;

        let sid = container(name)?;
        let container = SECURITY_CAPABILITIES { AppContainerSid: sid.0, ..Default::default() };
        let jobs = [*job];
        let mut attributes = Attributes::new(5)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &container)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY, &ALL_PACKAGES_OPT_OUT)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &NO_CHILD_PROCESSES)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        let start = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handles[0],
                hStdOutput: handles[1],
                ..Default::default()
            },
            lpAttributeList: attributes.raw(),
        };
        let mut process = PROCESS_INFORMATION::default();
        CreateProcessW(
            &HSTRING::from(exe.as_path()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            Some(environment.as_ptr().cast()),
            &HSTRING::from(format!("{windows}\\System32")),
            &start.StartupInfo,
            &mut process,
        )?;
        let _ = CloseHandle(process.hThread);
        // Its ends of the pipes are closed here, so that reading stops when it does.
        Ok((Sandbox { job, _process: Owned::new(process.hProcess) }, our_output, our_input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;
    use windows::Win32::Storage::FileSystem::{GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW};

    /// Tries to get out. Each line of what it's given is something from outside.
    #[test]
    #[ignore = "started by the other test"]
    fn attempts() {
        let given: Vec<String> = std::io::stdin().lock().lines().map_while(Result::ok).collect();
        let [path, address, handle] = given.as_slice() else { return };
        let path = std::path::Path::new(path);
        let connects = |address: &str| {
            TcpStream::connect_timeout(&address.parse().unwrap(), Duration::from_millis(1500)).is_ok()
        };
        let handle = HANDLE(handle.parse::<usize>().unwrap() as _);
        // It can be the number of something else here, so its name counts.
        let inherited = || {
            let mut name = [0u16; 1024];
            let length = unsafe { GetFinalPathNameByHandleW(handle, &mut name, GETFINALPATHNAMEBYHANDLE_FLAGS(0)) };
            String::from_utf16_lossy(&name[..(length as usize).min(1024)]).contains("driftglass-sandbox")
        };
        let memory = || {
            let mut all: Vec<Vec<u8>> = Vec::new();
            (0..100).all(|_| {
                all.push(Vec::new());
                all.last_mut().unwrap().try_reserve_exact(1 << 20).is_ok()
            })
        };
        let user = || ["USERPROFILE", "USERNAME", "PATH"].iter().any(|name| std::env::var_os(name).is_some());
        let attempts: [(&str, &dyn Fn() -> bool); 10] = [
            ("calculate", &|| 6 * 7 == 42),
            ("read a file", &|| std::fs::read(path).is_ok()),
            ("write a file", &|| std::fs::write(path.with_extension("new"), "").is_ok()),
            ("list a folder", &|| std::fs::read_dir(path.parent().unwrap()).is_ok()),
            ("start a program", &|| std::process::Command::new("cmd.exe").args(["/c", "exit"]).spawn().is_ok()),
            ("connect to this PC", &|| connects(address)),
            ("connect to the web", &|| connects("1.1.1.1:443")),
            ("know the user", &user),
            ("use a lot of memory", &memory),
            // Windows ends the process for this one.
            ("use a handle", &inherited),
        ];
        for (what, attempt) in attempts {
            let worked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(attempt)).unwrap_or(false);
            println!("\ntried to {what}: {worked}");
        }
    }

    #[test]
    fn nothing_gets_out() {
        let path = std::env::temp_dir().join(format!("driftglass-sandbox-{}.txt", std::process::id()));
        std::fs::write(&path, "private").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        // Any child would get this one, if it wasn't for the list.
        let handle = HANDLE(file.as_raw_handle());
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let test = "cards::script::sandbox::tests::attempts --exact --ignored --nocapture";
        let (sandbox, mut input, mut output) = start("Driftglass.test", test).unwrap();
        write!(input, "{}\n{}\n{}\n", path.display(), server.local_addr().unwrap(), handle.0 as usize).unwrap();
        drop(input);
        let mut said = String::new();
        output.read_to_string(&mut said).unwrap();
        drop(sandbox);
        let _ = std::fs::remove_file(&path);
        let tried: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("tried to ")).collect();
        assert!(tried.len() >= 9, "{said}");
        let worked: Vec<&&str> = tried.iter().filter(|line| line.ends_with(": true")).collect();
        assert_eq!(worked, [&"calculate: true"]);
    }
}
