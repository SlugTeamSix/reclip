//! Windows Shell recycling on the gallery's dedicated worker thread.
use super::{Clip, SystemTime, fs, io};
use std::{
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::{
    Foundation::{E_ABORT, HANDLE, HWND},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FileDispositionInfo, FileIdInfo, GetDriveTypeW,
        GetFileInformationByHandle, GetFileInformationByHandleEx, SetFileInformationByHandle,
    },
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        WindowsProgramming::DRIVE_FIXED,
    },
    UI::Shell::{
        FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_NORECURSION, FOF_SILENT,
        FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE,
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
        IShellItem, SHCreateItemFromParsingName, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    },
};
use windows_core::{ComObject, HRESULT, HSTRING, PCWSTR, Ref, Result as ComResult, implement};

pub(super) fn check_drive(path: &Path) -> io::Result<()> {
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        || components.any(|part| part.as_os_str().to_string_lossy().contains(':'))
        || unsafe { GetDriveTypeW(&HSTRING::from(path.ancestors().last().unwrap())) } != DRIVE_FIXED
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Only local fixed drives support safe recycling",
        ));
    }
    Ok(())
}

pub(super) fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

fn open(path: &Path) -> io::Result<fs::File> {
    fs::File::options()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

pub(super) fn file_id(file: &fs::File) -> io::Result<FILE_ID_INFO> {
    let meta = file.metadata()?;
    if !meta.is_file() || is_reparse_point(&meta) {
        return Err(io::Error::other(
            "The selected clip is no longer a regular file",
        ));
    }
    let mut id = FILE_ID_INFO::default();
    // The borrowed handle and the correctly sized FILE_ID_INFO live through this call.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )?;
    }
    Ok(id)
}

fn same_file(path: &Path, id: FILE_ID_INFO) -> bool {
    open(path)
        .and_then(|file| file_id(&file))
        .is_ok_and(|actual| actual == id)
}

pub(super) fn identity(path: &Path) -> io::Result<FILE_ID_INFO> {
    // Metadata access is sufficient while the player still has the video open.
    let file = fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    file_id(&file)
}

pub(super) fn move_to_bin(
    clip: &Clip,
    expected: FILE_ID_INFO,
    owner: Option<std::num::NonZeroIsize>,
) -> io::Result<()> {
    // A dedicated STA is required for IFileOperation. Drop all Shell interfaces first.
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    with_recovery(clip, expected, |path, id| shell_recycle(path, id, owner))
}

// Even a recycle request can become a permanent delete if the file exceeds
// the bin quota. Keep a second name for the same bytes until the Shell has
// supplied the bin item. Creating a hard link never overwrites an existing file.
fn with_recovery(
    clip: &Clip,
    expected: FILE_ID_INFO,
    perform: impl FnOnce(&Path, FILE_ID_INFO) -> io::Result<()>,
) -> io::Result<()> {
    let source = open(&clip.path)?;
    let meta = source.metadata()?;
    clip.check(&meta)?;
    if meta.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The clip is read-only",
        ));
    }
    let id = file_id(&source)?;
    if id != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The clip was replaced during confirmation",
        ));
    }
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let backup = clip.path.with_file_name(format!(
        ".reclip-restore-{}-{stamp:x}.mp4",
        std::process::id()
    ));
    fs::hard_link(&clip.path, &backup).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Cannot safely recycle clips in this folder ({error})"),
        )
    })?;
    let recovery_error =
        || io::Error::other(format!("Check the recovery link at {}", backup.display()));
    if !same_file(&backup, id) {
        return Err(recovery_error());
    }
    let result = perform(&clip.path, id);
    drop(source);
    if result.is_err() && !same_file(&clip.path, id) {
        // Another file may have appeared at the original name. Never replace it.
        if !same_file(&backup, id) {
            return Err(recovery_error());
        }
        fs::hard_link(&backup, &clip.path).map_err(|_| recovery_error())?;
    }
    // Shell extensions and virus scanners can briefly keep a handle open.
    for retry in 0..=5 {
        match release_link(&backup, id) {
            Ok(()) => break,
            Err(err) if retry < 5 && err.raw_os_error() == Some(32) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(_) => return Err(recovery_error()),
        }
    }
    result
}

// Remove only the verified link, by handle. Refuse to remove the last copy even
// if the Shell reported success. No other delete can start while we hold this handle.
fn release_link(path: &Path, id: FILE_ID_INFO) -> io::Result<()> {
    let link = fs::File::options()
        .access_mode((DELETE | FILE_READ_ATTRIBUTES).0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let handle = HANDLE(link.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info)? };
    if info.nNumberOfLinks < 2 || file_id(&link)? != id {
        return Err(io::Error::other("Cannot safely release the recovery link"));
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // The validated handle stays open and the disposition data is valid until return.
    unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )?;
    }
    Ok(())
}

fn shell_recycle(
    path: &Path,
    id: FILE_ID_INFO,
    owner: Option<std::num::NonZeroIsize>,
) -> io::Result<()> {
    let sink = ComObject::new(RecycleOnly {
        path: path.to_owned(),
        id,
        recycled: AtomicBool::new(false),
    });
    // The caller initialized COM. All objects stay alive through PerformOperations.
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        if let Some(owner) = owner {
            // The gallery holds its window open until this worker returns.
            operation.SetOwnerWindow(HWND(owner.get() as _))?;
        }
        operation.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOFX_ADDUNDORECORD
                | FOF_NO_CONNECTED_ELEMENTS
                | FOF_NORECURSION
                | FOF_NOERRORUI
                | FOFX_EARLYFAILURE
                | FOF_SILENT
                | FOF_NOCONFIRMATION
                | FOF_WANTNUKEWARNING,
        )?;
        operation.DeleteItem(&item, &sink.to_interface::<IFileOperationProgressSink>())?;
        let performed = operation.PerformOperations();
        let aborted = operation.GetAnyOperationsAborted()?;
        performed?;
        if aborted.as_bool() || !sink.recycled.load(Ordering::Acquire) {
            return Err(io::Error::other(
                "Windows could not move the clip to the Recycle Bin",
            ));
        }
    }
    Ok(())
}

#[implement(IFileOperationProgressSink)]
struct RecycleOnly {
    path: PathBuf,
    id: FILE_ID_INFO,
    recycled: AtomicBool,
}

type Item<'a> = Ref<'a, IShellItem>;

// IFileOperationProgressSink requires callbacks for all Shell operations.
macro_rules! ignore_events {
    ($($event:ident($($arg:ty),*);)*) => {$(
        fn $event(&self, $(_: $arg),*) -> ComResult<()> { Ok(()) }
    )*};
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item) -> ComResult<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 || !same_file(&self.path, self.id) {
            return Err(E_ABORT.into());
        }
        Ok(())
    }

    fn PostDeleteItem(&self, _: u32, _: Item, status: HRESULT, bin_item: Item) -> ComResult<()> {
        self.recycled.store(
            status.is_ok() && bin_item.as_ref().is_some(),
            Ordering::Release,
        );
        status.ok()
    }

    ignore_events! {
        StartOperations();
        FinishOperations(HRESULT);
        PreRenameItem(u32, Item, &PCWSTR);
        PostRenameItem(u32, Item, &PCWSTR, HRESULT, Item);
        PreMoveItem(u32, Item, Item, &PCWSTR);
        PostMoveItem(u32, Item, Item, &PCWSTR, HRESULT, Item);
        PreCopyItem(u32, Item, Item, &PCWSTR);
        PostCopyItem(u32, Item, Item, &PCWSTR, HRESULT, Item);
        PreNewItem(u32, Item, &PCWSTR);
        PostNewItem(u32, Item, &PCWSTR, &PCWSTR, u32, HRESULT, Item);
        UpdateProgress(u32, u32);
        ResetTimer();
        PauseTimer();
        ResumeTimer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::scan;

    fn fixture() -> (tempfile::TempDir, Clip) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("test.mp4"), b"clip").unwrap();
        let clip = scan(dir.path()).unwrap().pop().unwrap();
        (dir, clip)
    }

    #[test]
    fn remote_paths_and_alternate_streams_are_rejected() {
        assert!(check_drive(Path::new(r"\\host\share\clip.mp4")).is_err());
        assert!(check_drive(Path::new(r"C:\clips\file:stream.mp4")).is_err());
    }

    #[test]
    fn replacing_a_file_while_confirmation_is_open_is_rejected_by_id() {
        let (folder, clip) = fixture();
        let expected = identity(&clip.path).unwrap();
        fs::rename(&clip.path, folder.path().join("previous")).unwrap();
        fs::write(&clip.path, b"else").unwrap();
        // Simulate a replacement with the same directory-entry metadata.
        let current = scan(folder.path()).unwrap().pop().unwrap();
        let error = with_recovery(&current, expected, |_, _| {
            panic!("passed a replacement to the Shell")
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(clip.path).unwrap(), b"else");
    }

    #[test]
    fn permanent_delete_and_missing_bin_item_are_rejected_and_original_restored() {
        let (folder, clip) = fixture();
        let error = with_recovery(&clip, identity(&clip.path).unwrap(), |path, id| {
            let sink = ComObject::new(RecycleOnly {
                path: path.to_owned(),
                id,
                recycled: AtomicBool::new(false),
            });
            let events = sink.to_interface::<IFileOperationProgressSink>();
            let recycle = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
            // Exercise our own callbacks without touching the system Recycle Bin.
            unsafe {
                assert!(events.PreDeleteItem(0, None).is_err());
                events.PreDeleteItem(recycle, None).unwrap();
                fs::remove_file(path)?;
                events
                    .PostDeleteItem(recycle, None, HRESULT(0), None)
                    .unwrap();
            }
            assert!(!sink.recycled.load(Ordering::Acquire));
            Err(io::Error::other("no bin item"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "no bin item");
        assert_eq!(fs::read(&clip.path).unwrap(), b"clip");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn successful_move_cleans_up_only_our_temporary_link() {
        let (folder, clip) = fixture();
        let target = folder.path().join("simulated bin");
        with_recovery(&clip, identity(&clip.path).unwrap(), |path, _| {
            fs::rename(path, &target)
        })
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"clip");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn cleanup_cannot_remove_a_replacement_or_the_final_link() {
        let (folder, clip) = fixture();
        let id = file_id(&open(&clip.path).unwrap()).unwrap();
        assert!(release_link(&clip.path, id).is_err());
        let replacement = folder.path().join("replacement");
        fs::write(&replacement, b"new").unwrap();
        fs::hard_link(&replacement, folder.path().join("another link")).unwrap();
        assert!(release_link(&replacement, id).is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"clip");
        assert_eq!(fs::read(&replacement).unwrap(), b"new");
    }

    #[test]
    fn recovery_never_overwrites_a_new_file_in_the_same_location() {
        let (folder, clip) = fixture();
        let error = with_recovery(&clip, identity(&clip.path).unwrap(), |path, id| {
            fs::rename(path, folder.path().join("moved"))?;
            fs::write(path, b"new")?;
            assert!(!same_file(path, id));
            Err(io::Error::other("interrupted"))
        })
        .unwrap_err();
        assert_eq!(fs::read(&clip.path).unwrap(), b"new");
        let backup = fs::read_dir(folder.path())
            .unwrap()
            .flatten()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".reclip-restore-")
            })
            .unwrap()
            .path();
        assert_eq!(fs::read(&backup).unwrap(), b"clip");
        assert!(error.to_string().contains(&*backup.to_string_lossy()));
    }
}
