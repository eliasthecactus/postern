//! Folders, printers and smart cards of this computer that a remote desktop may use.

use std::path::Path;

use ironrdp_rdpdr::backend::RdpdrBackendFactory;

use crate::model::{Drive, RdpOptions};

type Factory = Box<dyn RdpdrBackendFactory + Send>;

/// Smart cards need the service of Windows. Elsewhere the server would wait for an answer forever.
pub const SMART_CARDS: bool = cfg!(windows);

pub struct Devices {
    pub factory: Factory,
    pub printers: bool,
    pub smart_card: bool,
}

/// Without links on the way to the folder. The library opens nothing in a folder that is behind one.
fn real(path: &str) -> String {
    let real = std::fs::canonicalize(path).ok().filter(|_| cfg!(not(windows)));
    real.and_then(|p| p.into_os_string().into_string().ok()).unwrap_or_else(|| path.to_owned())
}

/// What the options ask for, and what could not be had. `None` if there is nothing to share.
pub fn prepare(options: &RdpOptions) -> (Option<Devices>, Vec<String>) {
    let mut problems = Vec::new();
    let mut drives: Vec<(u32, Drive)> = Vec::new();
    for drive in &options.drives {
        let path = drive.path.trim();
        if path.is_empty() {
            continue;
        }
        if !Path::new(path).is_absolute() || !Path::new(path).is_dir() {
            problems.push(format!("The folder {path} is not there, so the desktop does not get it."));
            continue;
        }
        let name = name(drive, &drives);
        let number = 100 + drives.len() as u32;
        drives.push((number, Drive { name, path: real(path), read_only: drive.read_only }));
    }
    let smart_card = options.smart_card && SMART_CARDS;
    if options.smart_card && !SMART_CARDS {
        problems.push("Smart cards work in the built-in client on Windows only.".into());
    }
    if drives.is_empty() && !options.printers && !smart_card {
        return (None, problems);
    }
    match factory(drives, options.printers, smart_card) {
        Ok(factory) => (Some(Devices { factory, printers: options.printers, smart_card }), problems),
        Err(e) => {
            problems.push(format!("The folders and devices of this computer could not be shared: {e}"));
            (None, problems)
        }
    }
}

/// The name that Windows shows. Some characters mean something else there, and two folders need two names.
fn name(drive: &Drive, others: &[(u32, Drive)]) -> String {
    let given = drive.name.trim();
    let folder = Path::new(drive.path.trim()).file_name().unwrap_or_default().to_string_lossy();
    let name = if given.is_empty() { &folder } else { given };
    let name: String =
        name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let name = if name.is_empty() { "Folder".to_owned() } else { name };
    let taken = |name: &str| others.iter().any(|(_, d)| d.name.eq_ignore_ascii_case(name));
    if !taken(&name) {
        return name;
    }
    (2..).map(|n| format!("{name} {n}")).find(|n| !taken(n)).unwrap_or(name)
}

#[cfg(windows)]
fn factory(drives: Vec<(u32, Drive)>, printers: bool, smart_card: bool) -> Result<Factory, String> {
    use ironrdp_rdpdr_native::{
        RedirectedDrive, WindowsPrinterRedirection, WindowsPrinterSelection, WindowsRdpdrBackendFactory,
    };
    let drives = drives.into_iter().map(|(number, d)| {
        RedirectedDrive::new(number, d.name, &d.path, d.read_only).map_err(|e| format!("{}: {e}", d.path))
    });
    let mut factory = WindowsRdpdrBackendFactory::from_drives(drives.collect::<Result<_, _>>()?)
        .map_err(|e| e.to_string())?
        .with_smartcard(smart_card);
    if printers {
        factory = factory.with_printer_redirection(WindowsPrinterRedirection::new(WindowsPrinterSelection::All));
    }
    Ok(Box::new(factory))
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps, reason = "it can fail on Windows")]
fn factory(drives: Vec<(u32, Drive)>, printers: bool, _: bool) -> Result<Factory, String> {
    Ok(Box::new(unix::Shares { drives, printers }))
}

#[cfg(not(windows))]
mod unix {
    //! The library shares one folder that can be written to. This makes it several, each with its own rules.

    use std::collections::HashMap;

    use ironrdp_pdu::{PduResult, encode_err};
    use ironrdp_rdpdr::{
        backend::{
            RdpdrBackend, RdpdrBackendFactory, RdpdrBackendFactoryResult, RdpdrBackendProduct, RdpdrDrive, RdpdrPrinter,
        },
        pdu::{
            RdpdrPdu,
            efs::{
                ClientDriveSetInformationResponse, ClientDriveSetSecurityResponse, CreateDisposition, CreateOptions,
                DesiredAccess, DeviceControlRequest, DeviceCreateRequest, DeviceCreateResponse,
                DeviceFlushBuffersResponse, DeviceIoRequest, DeviceIoResponse, DeviceWriteResponse,
                FileInformationClass, Information, NtStatus, PrinterIoRequest, ServerDeviceAnnounceResponse,
                ServerDriveIoRequest as Request,
            },
            esc::{ScardCall, ScardIoCtlCode},
        },
    };
    use ironrdp_rdpdr_native::{backend::NixRdpdrBackend, printer::PrintTarget};
    use ironrdp_svc::SvcMessage;

    use crate::model::Drive;

    const PRINTER: u32 = 50;
    /// Windows has this driver on board. It makes PostScript, which the print system here can take.
    const PRINTER_DRIVER: &str = "MS Publisher Imagesetter";

    #[derive(Debug)]
    pub struct Shares {
        pub drives: Vec<(u32, Drive)>,
        pub printers: bool,
    }

    impl RdpdrBackendFactory for Shares {
        fn build_rdpdr_backend(&self) -> RdpdrBackendFactoryResult<RdpdrBackendProduct> {
            let folder = |(number, drive): &(u32, Drive)| {
                (*number, Folder { files: NixRdpdrBackend::new(drive.path.clone()), read_only: drive.read_only })
            };
            // It has no folder of its own, and none of the numbers of the folders lead to it.
            let printer = self
                .printers
                .then(|| NixRdpdrBackend::new("/var/empty".into()).with_printer(PRINTER, PrintTarget::DefaultPrinter));
            let backend = Shared { folders: self.drives.iter().map(folder).collect(), printer };
            let drives = self.drives.iter().map(|(number, d)| RdpdrDrive::new(*number, d.name.clone())).collect();
            let product = RdpdrBackendProduct::new(Box::new(backend), drives);
            Ok(if self.printers {
                let name = if cfg!(target_os = "macos") { "Mac printer" } else { "Local printer" };
                product.with_printer(RdpdrPrinter::new(PRINTER, name.into(), PRINTER_DRIVER.into()))
            } else {
                product
            })
        }
    }

    #[derive(Debug)]
    struct Folder {
        files: NixRdpdrBackend,
        read_only: bool,
    }

    #[derive(Debug)]
    struct Shared {
        folders: HashMap<u32, Folder>,
        printer: Option<NixRdpdrBackend>,
    }

    ironrdp_core::impl_as_any!(Shared);

    fn device(request: &Request) -> u32 {
        match request {
            Request::ServerCreateDriveRequest(r) => &r.device_io_request,
            Request::ServerDriveQueryInformationRequest(r) => &r.device_io_request,
            Request::DeviceCloseRequest(r) => &r.device_io_request,
            Request::ServerDriveQueryDirectoryRequest(r) => &r.device_io_request,
            Request::ServerDriveNotifyChangeDirectoryRequest(r) => &r.device_io_request,
            Request::ServerDriveQueryVolumeInformationRequest(r) => &r.device_io_request,
            Request::DeviceControlRequest(r) => &r.header,
            Request::DeviceReadRequest(r) => &r.device_io_request,
            Request::DeviceWriteRequest(r) => &r.device_io_request,
            Request::DeviceFlushBuffersRequest(r) => &r.device_io_request,
            Request::ServerDriveSetInformationRequest(r) => &r.device_io_request,
            Request::ServerDriveLockControlRequest(r) => &r.device_io_request,
            Request::ServerDriveQuerySecurityRequest(r) => &r.device_io_request,
            Request::ServerDriveSetSecurityRequest(r) => &r.device_io_request,
        }
        .device_id
    }

    /// Whether opening a file like this could change something.
    fn changes(request: &DeviceCreateRequest) -> bool {
        let access = DesiredAccess::FILE_WRITE_DATA_OR_FILE_ADD_FILE
            | DesiredAccess::FILE_APPEND_DATA_OR_FILE_ADD_SUBDIRECTORY
            | DesiredAccess::FILE_WRITE_EA
            | DesiredAccess::FILE_DELETE_CHILD
            | DesiredAccess::FILE_WRITE_ATTRIBUTES
            | DesiredAccess::DELETE
            | DesiredAccess::WRITE_DAC
            | DesiredAccess::WRITE_OWNER
            | DesiredAccess::GENERIC_ALL
            | DesiredAccess::GENERIC_WRITE;
        let opens = [CreateDisposition::FILE_OPEN, CreateDisposition::FILE_OPEN_IF];
        !opens.contains(&request.create_disposition)
            || request.desired_access.intersects(access)
            || request.create_options.contains(CreateOptions::FILE_DELETE_ON_CLOSE)
    }

    /// The answer to a request that would change a folder that may only be read, or the request as it may go on.
    fn only_reading(request: Request) -> PduResult<Result<Request, RdpdrPdu>> {
        let no = |request: DeviceIoRequest| DeviceIoResponse::new(request, NtStatus::ACCESS_DENIED);
        Ok(Err(match request {
            Request::ServerCreateDriveRequest(r) if changes(&r) => {
                RdpdrPdu::DeviceCreateResponse(DeviceCreateResponse {
                    device_io_reply: no(r.device_io_request),
                    file_id: 0,
                    information: Information::empty(),
                })
            }
            Request::ServerCreateDriveRequest(mut r) => {
                // "Open, or make a new one" and "whatever I may do" both have a harmless half.
                r.create_disposition = CreateDisposition::FILE_OPEN;
                if r.desired_access.contains(DesiredAccess::MAXIMUM_ALLOWED) {
                    r.desired_access.remove(DesiredAccess::MAXIMUM_ALLOWED);
                    r.desired_access.insert(DesiredAccess::GENERIC_READ | DesiredAccess::GENERIC_EXECUTE);
                }
                return Ok(Ok(Request::ServerCreateDriveRequest(r)));
            }
            Request::DeviceWriteRequest(r) => RdpdrPdu::DeviceWriteResponse(DeviceWriteResponse {
                device_io_reply: no(r.device_io_request),
                length: 0,
            }),
            Request::ServerDriveSetInformationRequest(r) => RdpdrPdu::ClientDriveSetInformationResponse(
                ClientDriveSetInformationResponse::new(&r, NtStatus::ACCESS_DENIED).map_err(|e| encode_err!(e))?,
            ),
            Request::ServerDriveSetSecurityRequest(r) => RdpdrPdu::ClientDriveSetSecurityResponse(
                ClientDriveSetSecurityResponse::new(&r, NtStatus::ACCESS_DENIED).map_err(|e| encode_err!(e))?,
            ),
            other => return Ok(Ok(other)),
        }))
    }

    /// xrdp writes some paths with the slashes of Linux. The library checks them afterwards, and knows only those of
    /// Windows. In a name, neither is possible.
    fn with_backslashes(mut request: Request) -> Request {
        let path = match &mut request {
            Request::ServerCreateDriveRequest(r) => &mut r.path,
            Request::ServerDriveQueryDirectoryRequest(r) => &mut r.path,
            Request::ServerDriveSetInformationRequest(r) => match &mut r.set_buffer {
                FileInformationClass::Rename(to) => &mut to.file_name,
                _ => return request,
            },
            _ => return request,
        };
        *path = path.replace('/', "\\");
        request
    }

    impl RdpdrBackend for Shared {
        fn reset(&mut self) -> PduResult<()> {
            for folder in self.folders.values_mut() {
                folder.files.reset()?;
            }
            self.printer.as_mut().map_or(Ok(()), RdpdrBackend::reset)
        }

        fn handle_server_device_announce_response(&mut self, answer: ServerDeviceAnnounceResponse) -> PduResult<()> {
            match self.folders.get_mut(&answer.device_id) {
                Some(folder) => folder.files.handle_server_device_announce_response(answer),
                None => self.printer.as_mut().map_or(Ok(()), |p| p.handle_server_device_announce_response(answer)),
            }
        }

        fn handle_scard_call(
            &mut self,
            _: DeviceControlRequest<ScardIoCtlCode>,
            _: ScardCall,
        ) -> PduResult<Vec<SvcMessage>> {
            // No card reader is ever announced.
            Ok(Vec::new())
        }

        fn handle_drive_io_request(&mut self, request: Request) -> PduResult<Vec<SvcMessage>> {
            let Some(folder) = self.folders.get_mut(&device(&request)) else { return Ok(Vec::new()) };
            let request = match with_backslashes(request) {
                // Everything is with the operating system already. "Not supported" makes some programs give up.
                Request::DeviceFlushBuffersRequest(r) => {
                    let device_io_response = DeviceIoResponse::new(r.device_io_request, NtStatus::SUCCESS);
                    let answer = DeviceFlushBuffersResponse { device_io_response };
                    return Ok(vec![RdpdrPdu::DeviceFlushBuffersResponse(answer).into()]);
                }
                request if folder.read_only => match only_reading(request)? {
                    Ok(request) => request,
                    Err(answer) => return Ok(vec![answer.into()]),
                },
                request => request,
            };
            folder.files.handle_drive_io_request(request)
        }

        fn poll_deferred_messages(&mut self) -> PduResult<Vec<SvcMessage>> {
            let mut messages = Vec::new();
            for folder in self.folders.values_mut() {
                messages.extend(folder.files.poll_deferred_messages()?);
            }
            Ok(messages)
        }

        fn handle_printer_io_request(&mut self, request: PrinterIoRequest) -> PduResult<Vec<SvcMessage>> {
            self.printer.as_mut().map_or_else(|| Ok(Vec::new()), |p| p.handle_printer_io_request(request))
        }

        fn reject_printer_write(&mut self, request: DeviceIoRequest) -> PduResult<Vec<SvcMessage>> {
            self.printer.as_mut().map_or_else(|| Ok(Vec::new()), |p| p.reject_printer_write(request))
        }
    }

    #[cfg(test)]
    mod tests {
        use ironrdp_rdpdr::pdu::efs::{
            DeviceWriteRequest, FileAttributes, FileInformationClassLevel, MajorFunction, MinorFunction,
            ServerDriveQueryInformationRequest, ServerDriveSetInformationRequest, SharedAccess,
        };

        use super::*;

        fn header(device: u32, file: u32) -> DeviceIoRequest {
            DeviceIoRequest {
                device_id: device,
                file_id: file,
                completion_id: 9,
                major_function: MajorFunction::Create,
                minor_function: MinorFunction::from(0),
            }
        }

        fn open(device: u32, path: &str, access: DesiredAccess, how: CreateDisposition) -> Request {
            Request::ServerCreateDriveRequest(DeviceCreateRequest {
                device_io_request: header(device, 0),
                desired_access: access,
                allocation_size: 0,
                file_attributes: FileAttributes::empty(),
                shared_access: SharedAccess::empty(),
                create_disposition: how,
                create_options: CreateOptions::empty(),
                path: path.into(),
            })
        }

        /// The status and the number of the file that was opened.
        fn send(backend: &mut dyn RdpdrBackend, request: Request) -> (u32, u32) {
            let answer = backend.handle_drive_io_request(request).unwrap().remove(0).encode_unframed_pdu().unwrap();
            let word = |at: usize| answer.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
            (word(12), word(16))
        }

        #[test]
        fn a_folder_that_may_only_be_read_stays_as_it_is() {
            let (safe, free) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            for dir in [&safe, &free] {
                std::fs::write(dir.path().join("a.txt"), "before").unwrap();
            }
            let drive = |dir: &tempfile::TempDir, read_only| Drive {
                name: "x".into(),
                path: super::super::real(&dir.path().to_string_lossy()),
                read_only,
            };
            let shares =
                Shares { drives: vec![(100, drive(&safe, true)), (101, drive(&free, false))], printers: false };
            let product = shares.build_rdpdr_backend().unwrap();
            assert_eq!(product.initial_drives().len(), 2);
            let (mut backend, _) = product.into_parts();

            let (read, write) = (DesiredAccess::GENERIC_READ, DesiredAccess::GENERIC_WRITE);
            let (most, exists) = (DesiredAccess::MAXIMUM_ALLOWED, CreateDisposition::FILE_OPEN);
            let denied = u32::from(NtStatus::ACCESS_DENIED);
            for (path, access, how) in [
                ("\\a.txt", write, exists),
                ("\\a.txt", DesiredAccess::DELETE, exists),
                ("\\a.txt", read.clone(), CreateDisposition::FILE_OVERWRITE),
                ("\\new.txt", read.clone(), CreateDisposition::FILE_CREATE),
            ] {
                assert_eq!(send(&mut *backend, open(100, path, access.clone(), how)).0, denied, "{path} {access:?}");
                assert_eq!(send(&mut *backend, open(101, path, access, how)).0, 0, "{path}");
            }
            assert_ne!(send(&mut *backend, open(100, "\\new.txt", most.clone(), CreateDisposition::FILE_OPEN_IF)).0, 0);
            assert!(!safe.path().join("new.txt").exists() && free.path().join("new.txt").exists());

            // Slashes of Linux work, and lead out of the folder as little as the others.
            assert_eq!(send(&mut *backend, open(100, "/a.txt", read.clone(), exists)).0, 0);
            std::fs::create_dir(safe.path().join("sub")).unwrap();
            for path in ["/../a.txt", "\\..\\a.txt", "/sub/../../a.txt"] {
                assert_ne!(send(&mut *backend, open(100, path, read.clone(), exists)).0, 0, "{path}");
            }

            let (status, file) = send(&mut *backend, open(100, "\\a.txt", most, exists));
            assert_eq!(status, 0);
            let data =
                DeviceWriteRequest { device_io_request: header(100, file), offset: 0, write_data: b"after".to_vec() };
            assert_eq!(send(&mut *backend, Request::DeviceWriteRequest(data)).0, denied);
            let end =
                FileInformationClass::EndOfFile(ironrdp_rdpdr::pdu::efs::FileEndOfFileInformation { end_of_file: 0 });
            let cut = ServerDriveSetInformationRequest { device_io_request: header(100, file), set_buffer: end };
            assert_eq!(send(&mut *backend, Request::ServerDriveSetInformationRequest(cut)).0, denied);
            let look = ServerDriveQueryInformationRequest {
                device_io_request: header(100, file),
                file_info_class_lvl: FileInformationClassLevel::FILE_BASIC_INFORMATION,
            };
            assert_eq!(send(&mut *backend, Request::ServerDriveQueryInformationRequest(look)).0, 0);
            assert_eq!(std::fs::read_to_string(safe.path().join("a.txt")).unwrap(), "before");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_get_names_and_missing_ones_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        let drive = |name: &str, path: &str| Drive { name: name.into(), path: path.into(), read_only: false };
        let mut options = RdpOptions::default();
        assert!(prepare(&options).0.is_none());
        options.drives = vec![drive("a:b", &path), drive("a_b", &path), drive("", "/does/not/exist"), drive("x", " ")];
        let (devices, problems) = prepare(&options);
        assert_eq!(problems.len(), 1, "{problems:?}");
        let product = devices.unwrap().factory.build_rdpdr_backend().unwrap();
        let names: Vec<_> = product.initial_drives().iter().map(|d| d.name().to_owned()).collect();
        assert_eq!(names, ["a_b", "a_b 2"]);
    }
}
