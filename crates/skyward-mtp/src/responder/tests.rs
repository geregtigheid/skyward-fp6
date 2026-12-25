use super::*;
use std::io::Write;
use std::os::unix::fs::FileExt;

/// A folder of its own for a test, empty, under `TMPDIR`.
fn scratch(test: &str) -> PathBuf {
    let at = std::env::temp_dir().join(format!("skyward-mtp-responder-{test}-{}", std::process::id()));
    if at.exists() {
        fs::remove_dir_all(&at).unwrap();
    }
    fs::create_dir_all(&at).unwrap();
    at
}

fn device() -> Device {
    Device {
        manufacturer: "Maker".into(),
        model: "Model 1".into(),
        version: "1.0".into(),
        serial: "0123456789".into(),
        name: "Phone".into(),
        battery: Box::new(|| Some(76)),
    }
}

fn storage(top: &Path) -> Storage {
    Storage { top: top.to_path_buf(), description: "内部共享存储空间".into(), writable: true, leases: None }
}

fn cmd(code: u16, params: &[u32]) -> Command {
    Command { code, transaction: 1, params: params.to_vec() }
}

/// A responder offering `top`, with a session open.
fn open(top: &Path) -> Responder {
    let mut r = Responder::new(device(), TimeZone::UTC, Arc::default());
    assert!(r.offer(Slot::Internal, Some(storage(top))).unwrap().is_empty(), "no session to tell");
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[1]), None).code, response::OK);
    r
}

fn dataset(reply: Reply) -> Vec<u8> {
    assert_eq!(reply.code, response::OK, "{:?}", reply.why);
    match reply.data {
        Some(Outgoing::Dataset(bytes)) => bytes,
        other => panic!("not a dataset: {other:?}"),
    }
}

fn handles(r: &mut Responder, parent: u32, format: u32) -> Vec<u32> {
    let bytes = dataset(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[0xFFFF_FFFF, format, parent]), None));
    let mut rd = Reader::new(&bytes);
    let n = rd.u32().unwrap();
    (0..n).map(|_| rd.u32().unwrap()).collect()
}

/// What GetObjectInfo says: format, size, parent, association type, name
/// and time last changed.
#[derive(Debug, PartialEq)]
struct Info {
    format: u16,
    size: u32,
    parent: u32,
    association: u16,
    name: String,
    modified: String,
}

fn info(r: &mut Responder, h: u32) -> Info {
    let bytes = dataset(r.answer(&cmd(op::GET_OBJECT_INFO, &[h]), None));
    let mut rd = Reader::new(&bytes);
    // The storage it is in; [`storage_of`] tells it.
    rd.u32().unwrap();
    let format = rd.u16().unwrap();
    assert_eq!(rd.u16(), Some(0), "not protected");
    let size = rd.u32().unwrap();
    rd.u16().unwrap();
    for _ in 0..6 {
        rd.u32().unwrap();
    }
    let parent = rd.u32().unwrap();
    let association = rd.u16().unwrap();
    rd.u32().unwrap();
    rd.u32().unwrap();
    let name = rd.string().unwrap();
    let created = rd.string().unwrap();
    let modified = rd.string().unwrap();
    assert_eq!(created, modified);
    assert_eq!(rd.string().as_deref(), Some(""), "no keywords");
    assert!(rd.rest().is_empty());
    Info { format, size, parent, association, name, modified }
}

/// The handle of the entry named `name` in `parent`.
fn find(r: &mut Responder, parent: u32, name: &str) -> u32 {
    let all = handles(r, parent, 0);
    all.into_iter().find(|&h| info(r, h).name == name).unwrap_or_else(|| panic!("{name} is not listed"))
}

/// An object info as the computer sends it with SendObjectInfo.
fn object_info(format: u16, size: u32, name: &str, modified: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.u32(0).u16(format).u16(0).u32(size).u16(0);
    for _ in 0..7 {
        w.u32(0);
    }
    w.u16(0).u32(0).u32(0).string(name).string("").string(modified).string("");
    w.into_bytes()
}

/// Send a file the way the computer does: its info, then its contents
/// into the file the phone made. The handle and the response.
fn send(r: &mut Responder, parent: u32, name: &str, contents: &[u8], announced: u32) -> (u32, Reply) {
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[STORAGE_ID, parent]);
    assert!(matches!(r.incoming(&info_cmd), Incoming::Dataset));
    let made = r.answer(&info_cmd, Some(&object_info(format::TEXT, announced, name, "20261021T121500")));
    assert_eq!(made.code, response::OK, "{:?}", made.why);
    let handle = made.params[2];
    let send_cmd = cmd(op::SEND_OBJECT, &[]);
    let Incoming::File { mut file, offset, unbounded } = r.incoming(&send_cmd) else { panic!("the contents go into a file") };
    assert_eq!((offset, unbounded), (0, announced == u32::MAX));
    file.write_all(contents).unwrap();
    drop(file);
    (handle, r.received(&send_cmd, Received::Done(contents.len() as u64)).expect("an answer"))
}

#[test]
fn the_device_says_what_it_is_and_does_without_a_session() {
    let mut r = Responder::new(device(), TimeZone::UTC, Arc::default());
    let bytes = dataset(r.answer(&cmd(op::GET_DEVICE_INFO, &[]), None));
    let mut rd = Reader::new(&bytes);
    assert_eq!((rd.u16(), rd.u32(), rd.u16()), (Some(100), Some(6), Some(100)));
    assert_eq!(rd.string().as_deref(), Some("microsoft.com: 1.0; android.com: 1.0;"));
    assert_eq!(rd.u16(), Some(0));
    let mut array = || -> Vec<u16> { (0..rd.u32().unwrap()).map(|_| rd.u16().unwrap()).collect() };
    let (operations, events, properties, captured, accepted) = (array(), array(), array(), array(), array());
    assert!(operations.contains(&op::GET_PARTIAL_OBJECT_64) && operations.contains(&op::GET_OBJECT_PROP_LIST));
    assert!(!operations.contains(&op::SET_OBJECT_REFERENCES), "not offered");
    assert!(events.contains(&event::OBJECT_ADDED));
    assert!(properties.contains(&device::DEVICE_FRIENDLY_NAME));
    assert!(captured.is_empty(), "the phone takes no pictures over MTP");
    assert!(accepted.contains(&format::ASSOCIATION) && accepted.contains(&format::UNDEFINED));
    let strings: Vec<String> = (0..4).map(|_| rd.string().unwrap()).collect();
    assert_eq!(strings, ["Maker", "Model 1", "1.0", "0123456789"]);
    assert!(rd.rest().is_empty());
}

#[test]
fn a_session_opens_once_and_the_storage_needs_one() {
    let at = scratch("session");
    let mut r = Responder::new(device(), TimeZone::UTC, Arc::default());
    r.offer(Slot::Internal, Some(storage(&at))).unwrap();
    assert_eq!(r.answer(&cmd(op::GET_STORAGE_IDS, &[]), None).code, response::SESSION_NOT_OPEN);
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[]), None).code, response::INVALID_PARAMETER);
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[7]), None).code, response::OK);
    let again = r.answer(&cmd(op::OPEN_SESSION, &[8]), None);
    assert_eq!((again.code, again.params), (response::SESSION_ALREADY_OPEN, vec![7]));
    let ids = dataset(r.answer(&cmd(op::GET_STORAGE_IDS, &[]), None));
    assert_eq!(ids, [1, 0, 0, 0, 1, 0, 1, 0]);
    let bytes = dataset(r.answer(&cmd(op::GET_STORAGE_INFO, &[STORAGE_ID]), None));
    let mut rd = Reader::new(&bytes);
    assert_eq!((rd.u16(), rd.u16(), rd.u16()), (Some(storage::FIXED_RAM), Some(storage::HIERARCHICAL), Some(storage::READ_WRITE)));
    let (total, free) = (rd.u64().unwrap(), rd.u64().unwrap());
    assert!(total > 0 && free <= total);
    rd.u32().unwrap();
    assert_eq!(rd.string().as_deref(), Some("内部共享存储空间"));
    assert_eq!(rd.string().as_deref(), Some(""));
    assert_eq!(r.answer(&cmd(op::GET_STORAGE_INFO, &[0x0002_0001]), None).code, response::INVALID_STORAGE_ID);
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK);
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::SESSION_NOT_OPEN);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn entries_keep_their_handles_from_one_session_and_connection_to_the_next() {
    let at = scratch("sessions");
    fs::write(at.join("a.txt"), b"a").unwrap();
    let mut r = open(&at);
    let a = find(&mut r, 0xFFFF_FFFF, "a.txt");
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK);
    r.disconnected();
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[2]), None).code, response::OK);
    assert_eq!(info(&mut r, a).name, "a.txt", "the handle the last session had still names the file");
    r.offer(Slot::Internal, None).unwrap();
    r.offer(Slot::Internal, Some(storage(&at))).unwrap();
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[a]), None).code, response::INVALID_OBJECT_HANDLE, "a storage offered again starts afresh");
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn an_open_session_is_told_as_the_storage_goes_and_comes() {
    let at = scratch("offer");
    let mut r = open(&at);
    assert_eq!(r.offer(Slot::Internal, None).unwrap(), [Event { code: event::STORE_REMOVED, param: STORAGE_ID }]);
    assert_eq!(dataset(r.answer(&cmd(op::GET_STORAGE_IDS, &[]), None)), [0, 0, 0, 0]);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[0xFFFF_FFFF, 0, 0xFFFF_FFFF]), None).code, response::INVALID_STORAGE_ID);
    assert_eq!(r.offer(Slot::Internal, Some(storage(&at))).unwrap(), [Event { code: event::STORE_ADDED, param: STORAGE_ID }]);
    assert!(handles(&mut r, 0xFFFF_FFFF, 0).is_empty());
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn folders_list_their_entries_and_objects_describe_themselves() {
    let at = scratch("list");
    fs::create_dir_all(at.join("DCIM/Camera")).unwrap();
    fs::write(at.join("DCIM/Camera/IMG_1.jpg"), b"jpeg").unwrap();
    fs::write(at.join("notes.txt"), b"twelve bytes").unwrap();
    let mut r = open(&at);
    let top = handles(&mut r, 0xFFFF_FFFF, 0);
    assert_eq!(top.len(), 2);
    let dcim = find(&mut r, 0xFFFF_FFFF, "DCIM");
    let notes = find(&mut r, 0xFFFF_FFFF, "notes.txt");
    assert_eq!(
        info(&mut r, dcim),
        Info { format: format::ASSOCIATION, size: 0, parent: 0, association: 1, name: "DCIM".into(), modified: info(&mut r, dcim).modified }
    );
    let notes_info = info(&mut r, notes);
    assert_eq!((notes_info.format, notes_info.size, notes_info.parent, notes_info.association), (format::TEXT, 12, 0, 0));
    assert_eq!(notes_info.modified.len(), 15);
    let camera = find(&mut r, dcim, "Camera");
    let photo = find(&mut r, camera, "IMG_1.jpg");
    assert_eq!(info(&mut r, photo).parent, camera);
    assert_eq!(handles(&mut r, 0, 0).len(), 4, "a parent of 0 is every object");
    assert_eq!(handles(&mut r, 0, u32::from(format::EXIF_JPEG)), [photo]);
    let count = r.answer(&cmd(op::GET_NUM_OBJECTS, &[STORAGE_ID, 0, 0xFFFF_FFFF]), None);
    assert_eq!((count.code, count.params), (response::OK, vec![2]));
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[STORAGE_ID, 0, notes]), None).code, response::INVALID_PARENT_OBJECT);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[STORAGE_ID, 0, 999]), None).code, response::INVALID_OBJECT_HANDLE);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[999]), None).code, response::INVALID_OBJECT_HANDLE);
    fs::remove_dir_all(at.join("DCIM")).unwrap();
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[photo]), None).code, response::INVALID_OBJECT_HANDLE, "gone from the disk");
    fs::remove_dir_all(&at).unwrap();
}

/// The entries of an object property list: handle, property, type and the
/// value's bytes.
fn prop_list(bytes: &[u8]) -> Vec<(u32, u16, u16, Vec<u8>)> {
    let mut rd = Reader::new(bytes);
    let n = rd.u32().unwrap();
    let mut out = Vec::new();
    for _ in 0..n {
        let (h, code, kind) = (rd.u32().unwrap(), rd.u16().unwrap(), rd.u16().unwrap());
        let before = rd.rest();
        match kind {
            kind::UINT16 => drop(rd.u16()),
            kind::UINT32 => drop(rd.u32()),
            kind::UINT64 => drop(rd.u64()),
            kind::UINT128 => drop((rd.u64(), rd.u64())),
            kind::STR => drop(rd.string()),
            other => panic!("type {other:#x}"),
        }
        out.push((h, code, kind, before[..before.len() - rd.rest().len()].to_vec()));
    }
    assert!(rd.rest().is_empty());
    out
}

#[test]
fn property_lists_go_as_deep_as_the_stock_system_s() {
    let at = scratch("props");
    fs::create_dir_all(at.join("Music")).unwrap();
    fs::write(at.join("Music/song.mp3"), b"mp3").unwrap();
    fs::write(at.join("a.txt"), b"a").unwrap();
    let mut r = open(&at);
    let music = find(&mut r, 0xFFFF_FFFF, "Music");
    let a = find(&mut r, 0xFFFF_FFFF, "a.txt");
    let one = prop_list(&dataset(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[a, 0, 0xFFFF_FFFF, 0, 0]), None)));
    assert_eq!(one.len(), OBJECT_PROPERTIES.len());
    assert!(one.iter().all(|(h, ..)| *h == a));
    let size = one.iter().find(|(_, c, ..)| *c == prop::OBJECT_SIZE).unwrap();
    assert_eq!((size.2, size.3.as_slice()), (kind::UINT64, &1u64.to_le_bytes()[..]));
    let deep = prop_list(&dataset(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[music, 0, u32::from(prop::OBJECT_FILE_NAME), 0, 1]), None)));
    let mut names: Vec<String> = deep.iter().map(|(.., v)| Reader::new(v).string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["Music", "song.mp3"], "a folder's entries and the folder");
    let top = prop_list(&dataset(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[0, 0, u32::from(prop::PARENT_OBJECT), 0, 0]), None)));
    assert_eq!(top.len(), 2, "the top folder's entries");
    assert!(top.iter().all(|(.., v)| v.as_slice() == [0, 0, 0, 0]), "at the top, with no parent");
    let all = prop_list(&dataset(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[0xFFFF_FFFF, 0, u32::from(prop::OBJECT_FORMAT), 0, 0xFFFF_FFFF]), None)));
    assert_eq!(all.len(), 3, "every object");
    let only_mp3 = prop_list(&dataset(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[0xFFFF_FFFF, u32::from(format::MP3), u32::from(prop::OBJECT_FORMAT), 0, 0]), None)));
    assert_eq!(only_mp3.len(), 1);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[a, 0, 0, 0, 0]), None).code, response::PARAMETER_NOT_SUPPORTED);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[a, 0, 0, 1, 0]), None).code, response::SPECIFICATION_BY_GROUP_UNSUPPORTED);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[music, 0, 0xFFFF_FFFF, 0, 2]), None).code, response::SPECIFICATION_BY_DEPTH_UNSUPPORTED);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_PROP_LIST, &[a, 0, 0xDC99, 0, 0]), None).code, response::OBJECT_PROP_NOT_SUPPORTED);
    let value = dataset(r.answer(&cmd(op::GET_OBJECT_PROP_VALUE, &[a, u32::from(prop::OBJECT_FILE_NAME)]), None));
    assert_eq!(Reader::new(&value).string().as_deref(), Some("a.txt"));
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_PROP_VALUE, &[a, 0xDC99]), None).code, response::OBJECT_PROP_NOT_SUPPORTED);
    let supported = dataset(r.answer(&cmd(op::GET_OBJECT_PROPS_SUPPORTED, &[u32::from(format::UNDEFINED)]), None));
    assert_eq!(u32::from_le_bytes(supported[..4].try_into().unwrap()) as usize, OBJECT_PROPERTIES.len());
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn property_descriptions_say_what_can_be_set() {
    let mut r = Responder::new(device(), TimeZone::UTC, Arc::default());
    let name = dataset(r.answer(&cmd(op::GET_OBJECT_PROP_DESC, &[u32::from(prop::OBJECT_FILE_NAME), 0]), None));
    // Code, string, settable, empty default, no group, no form.
    assert_eq!(name, [0x07, 0xDC, 0xFF, 0xFF, 1, 0, 0, 0, 0, 0, form::NONE]);
    let modified = dataset(r.answer(&cmd(op::GET_OBJECT_PROP_DESC, &[u32::from(prop::DATE_MODIFIED), 0]), None));
    assert_eq!((modified[4], *modified.last().unwrap()), (0, form::DATE_TIME));
    let format_desc = dataset(r.answer(&cmd(op::GET_OBJECT_PROP_DESC, &[u32::from(prop::OBJECT_FORMAT), u32::from(format::MP3)]), None));
    assert_eq!(format_desc[5..7], format::MP3.to_le_bytes(), "the format asked about is the default");
    let id = dataset(r.answer(&cmd(op::GET_OBJECT_PROP_DESC, &[u32::from(prop::PERSISTENT_UID), 0]), None));
    assert_eq!(id.len(), 2 + 2 + 1 + 16 + 4 + 1);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_PROP_DESC, &[0xDC99, 0]), None).code, response::OBJECT_PROP_NOT_SUPPORTED);
}

#[test]
fn files_are_read_whole_or_in_pieces() {
    let at = scratch("read");
    fs::write(at.join("data.bin"), b"0123456789").unwrap();
    fs::create_dir(at.join("folder")).unwrap();
    let mut r = open(&at);
    let file = find(&mut r, 0xFFFF_FFFF, "data.bin");
    let folder = find(&mut r, 0xFFFF_FFFF, "folder");
    let piece = |reply: Reply| -> (Vec<u8>, Vec<u32>) {
        assert_eq!(reply.code, response::OK, "{:?}", reply.why);
        let Some(Outgoing::File { file, offset, length }) = reply.data else { panic!("not a file") };
        let mut buf = vec![0u8; length as usize];
        file.read_exact_at(&mut buf, offset).unwrap();
        (buf, reply.params)
    };
    assert_eq!(piece(r.answer(&cmd(op::GET_OBJECT, &[file]), None)), (b"0123456789".to_vec(), vec![]));
    assert_eq!(piece(r.answer(&cmd(op::GET_PARTIAL_OBJECT, &[file, 2, 3]), None)), (b"234".to_vec(), vec![3]));
    assert_eq!(piece(r.answer(&cmd(op::GET_PARTIAL_OBJECT, &[file, 8, 100]), None)), (b"89".to_vec(), vec![2]), "up to the end");
    assert_eq!(piece(r.answer(&cmd(op::GET_PARTIAL_OBJECT, &[file, 20, 5]), None)), (vec![], vec![0]), "past the end");
    assert_eq!(piece(r.answer(&cmd(op::GET_PARTIAL_OBJECT_64, &[file, 5, 0, 2]), None)), (b"56".to_vec(), vec![2]));
    assert_eq!(piece(r.answer(&cmd(op::GET_PARTIAL_OBJECT_64, &[file, 0, 1, 2]), None)), (vec![], vec![0]), "4 GiB in");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT, &[folder]), None).code, response::INVALID_OBJECT_HANDLE);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn a_file_sent_is_made_where_asked_with_its_time() {
    let at = scratch("send");
    fs::create_dir(at.join("Download")).unwrap();
    let mut r = open(&at);
    let download = find(&mut r, 0xFFFF_FFFF, "Download");
    let (h, done) = send(&mut r, download, "报告.txt", b"hello", 5);
    assert_eq!(done.code, response::OK, "{:?}", done.why);
    assert_eq!(fs::read(at.join("Download/报告.txt")).unwrap(), b"hello");
    assert_eq!(fs::metadata(at.join("Download/报告.txt")).unwrap().mtime(), 1_792_584_900, "the time the computer gave");
    assert_eq!(handles(&mut r, download, 0), [h], "listed under the handle it was given");
    assert_eq!(info(&mut r, h).name, "报告.txt");
    let (top, done) = send(&mut r, PARENT_ROOT, "top.txt", b"", 0);
    assert_eq!(done.code, response::OK);
    assert_eq!(info(&mut r, top).parent, 0);
    assert!(at.join("top.txt").exists());
    // 4 GiB or more: however much comes is the file.
    let (_, big) = send(&mut r, PARENT_ROOT, "big.bin", b"as much as came", u32::MAX);
    assert_eq!(big.code, response::OK);
    assert_eq!(fs::read(at.join("big.bin")).unwrap(), b"as much as came");
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn a_file_sent_short_or_stopped_is_not_left_behind() {
    let at = scratch("short");
    let mut r = open(&at);
    let (h, short) = send(&mut r, PARENT_ROOT, "short.txt", b"12345", 10);
    assert_eq!(short.code, response::INCOMPLETE_TRANSFER);
    assert!(!at.join("short.txt").exists());
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[h]), None).code, response::INVALID_OBJECT_HANDLE);
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[STORAGE_ID, PARENT_ROOT]);
    r.incoming(&info_cmd);
    assert_eq!(r.answer(&info_cmd, Some(&object_info(format::UNDEFINED, 100, "stopped.bin", ""))).code, response::OK);
    let send_cmd = cmd(op::SEND_OBJECT, &[]);
    assert!(matches!(r.incoming(&send_cmd), Incoming::File { .. }));
    assert!(r.received(&send_cmd, Received::Stopped).is_none(), "a cancelled transfer has no answer");
    assert!(!at.join("stopped.bin").exists());
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn send_object_needs_the_info_right_before_it() {
    let at = scratch("order");
    let mut r = open(&at);
    let refused = |r: &mut Responder| match r.incoming(&cmd(op::SEND_OBJECT, &[])) {
        Incoming::Refused(reply) => reply.code,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(&mut r), response::NO_VALID_OBJECT_INFO);
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[STORAGE_ID, PARENT_ROOT]);
    r.incoming(&info_cmd);
    assert_eq!(r.answer(&info_cmd, Some(&object_info(format::TEXT, 1, "x.txt", ""))).code, response::OK);
    let between = cmd(op::GET_STORAGE_IDS, &[]);
    r.incoming(&between);
    r.answer(&between, None);
    assert_eq!(refused(&mut r), response::NO_VALID_OBJECT_INFO, "something else came between");
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn folders_are_made_and_names_are_checked() {
    let at = scratch("folders");
    fs::write(at.join("file.txt"), b"f").unwrap();
    let mut r = open(&at);
    let file = find(&mut r, 0xFFFF_FFFF, "file.txt");
    let make = |r: &mut Responder, parent: u32, format: u16, name: &str| {
        let c = cmd(op::SEND_OBJECT_INFO, &[STORAGE_ID, parent]);
        r.incoming(&c);
        r.answer(&c, Some(&object_info(format, 0, name, "")))
    };
    let made = make(&mut r, PARENT_ROOT, format::ASSOCIATION, "新建文件夹");
    assert_eq!(made.code, response::OK);
    assert!(at.join("新建文件夹").is_dir());
    let send_cmd = cmd(op::SEND_OBJECT, &[]);
    assert!(matches!(r.incoming(&send_cmd), Incoming::Dataset), "a folder sends nothing");
    assert_eq!(r.answer(&send_cmd, Some(&[])).code, response::OK);
    assert_eq!(info(&mut r, made.params[2]).format, format::ASSOCIATION);
    for bad in ["", ".", "..", "a/b"] {
        assert_eq!(make(&mut r, PARENT_ROOT, format::TEXT, bad).code, response::INVALID_PARAMETER, "{bad:?}");
    }
    assert_eq!(make(&mut r, PARENT_ROOT, format::TEXT, "file.txt").code, response::GENERAL_ERROR, "the name is taken");
    assert_eq!(make(&mut r, file, format::TEXT, "inside.txt").code, response::INVALID_PARENT_OBJECT);
    assert_eq!(make(&mut r, 999, format::TEXT, "lost.txt").code, response::INVALID_OBJECT_HANDLE);
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[STORAGE_ID, PARENT_ROOT]);
    r.incoming(&info_cmd);
    assert_eq!(r.answer(&info_cmd, Some(&[1, 2, 3])).code, response::INVALID_PARAMETER, "cut short");
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn objects_are_renamed_moved_copied_and_deleted() {
    let at = scratch("work");
    fs::create_dir_all(at.join("into/deep")).unwrap();
    fs::write(at.join("a.txt"), b"a").unwrap();
    fs::write(at.join("b.txt"), b"b").unwrap();
    let mut r = open(&at);
    let (a, into) = (find(&mut r, 0xFFFF_FFFF, "a.txt"), find(&mut r, 0xFFFF_FFFF, "into"));
    let rename = |r: &mut Responder, h: u32, name: &str| {
        let c = cmd(op::SET_OBJECT_PROP_VALUE, &[h, u32::from(prop::OBJECT_FILE_NAME)]);
        assert!(matches!(r.incoming(&c), Incoming::Dataset));
        let mut w = Writer::new();
        w.string(name);
        r.answer(&c, Some(&w.into_bytes())).code
    };
    assert_eq!(rename(&mut r, a, "c.txt"), response::OK);
    assert!(at.join("c.txt").exists() && !at.join("a.txt").exists());
    assert_eq!(info(&mut r, a).name, "c.txt", "the same handle");
    assert_eq!(rename(&mut r, a, "b.txt"), response::GENERAL_ERROR, "the name is taken");
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[a, STORAGE_ID, into]), None).code, response::OK);
    assert!(at.join("into/c.txt").exists());
    assert_eq!(info(&mut r, a).parent, into);
    assert_eq!(handles(&mut r, into, 0).len(), 2, "the folder read after the move has both");
    let copied = r.answer(&cmd(op::COPY_OBJECT, &[a, STORAGE_ID, 0]), None);
    assert_eq!(copied.code, response::OK, "{:?}", copied.why);
    let copy = copied.params[0];
    assert_ne!(copy, a);
    assert_eq!((fs::read(at.join("c.txt")).unwrap(), info(&mut r, copy).parent), (b"a".to_vec(), 0));
    assert_eq!(r.answer(&cmd(op::COPY_OBJECT, &[a, STORAGE_ID, 0]), None).code, response::GENERAL_ERROR, "the copy is there already");
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[into, STORAGE_ID, into]), None).code, response::GENERAL_ERROR, "not into itself");
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[a, STORAGE_ID, copy]), None).code, response::INVALID_PARENT_OBJECT);
    assert_eq!(r.answer(&cmd(op::DELETE_OBJECT, &[into]), None).code, response::OK);
    assert!(!at.join("into").exists(), "a folder goes with what is in it");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[a]), None).code, response::INVALID_OBJECT_HANDLE);
    assert_eq!(r.answer(&cmd(op::DELETE_OBJECT, &[into]), None).code, response::INVALID_OBJECT_HANDLE);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn files_are_edited_in_place() {
    let at = scratch("edit");
    fs::write(at.join("doc.txt"), b"abcdef").unwrap();
    let mut r = open(&at);
    let h = find(&mut r, 0xFFFF_FFFF, "doc.txt");
    let partial = cmd(op::SEND_PARTIAL_OBJECT, &[h, 2, 0, 3]);
    assert!(matches!(r.incoming(&partial), Incoming::Refused(_)), "not open to be edited");
    assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[h]), None).code, response::OK);
    assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[h]), None).code, response::GENERAL_ERROR, "open already");
    let Incoming::File { file, offset, unbounded: false } = r.incoming(&partial) else { panic!("the piece goes into the file") };
    file.write_all_at(b"XYZ", offset).unwrap();
    drop(file);
    let done = r.received(&partial, Received::Done(3)).unwrap();
    assert_eq!((done.code, done.params), (response::OK, vec![3]));
    let past = cmd(op::SEND_PARTIAL_OBJECT, &[h, 9, 0, 1]);
    assert!(matches!(r.incoming(&past), Incoming::Refused(_)), "past the end");
    assert_eq!(r.answer(&cmd(op::TRUNCATE_OBJECT, &[h, 4, 0]), None).code, response::OK);
    assert_eq!(r.answer(&cmd(op::END_EDIT_OBJECT, &[h]), None).code, response::OK);
    assert_eq!(fs::read(at.join("doc.txt")).unwrap(), b"abXY");
    assert_eq!(r.answer(&cmd(op::END_EDIT_OBJECT, &[h]), None).code, response::GENERAL_ERROR);
    assert_eq!(r.answer(&cmd(op::TRUNCATE_OBJECT, &[h, 0, 0]), None).code, response::GENERAL_ERROR);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn device_properties_are_described_read_and_set() {
    let mut r = Responder::new(device(), TimeZone::UTC, Arc::default());
    let name = |r: &mut Responder| Reader::new(&dataset(r.answer(&cmd(op::GET_DEVICE_PROP_VALUE, &[u32::from(device::DEVICE_FRIENDLY_NAME)]), None))).string().unwrap();
    assert_eq!(name(&mut r), "Phone");
    let desc = dataset(r.answer(&cmd(op::GET_DEVICE_PROP_DESC, &[u32::from(device::DEVICE_FRIENDLY_NAME)]), None));
    let mut rd = Reader::new(&desc);
    assert_eq!((rd.u16(), rd.u16(), rd.u8()), (Some(device::DEVICE_FRIENDLY_NAME), Some(kind::STR), Some(1)));
    assert_eq!((rd.string().as_deref(), rd.string().as_deref(), rd.u8()), (Some(""), Some("Phone"), Some(form::NONE)));
    let set = cmd(op::SET_DEVICE_PROP_VALUE, &[u32::from(device::DEVICE_FRIENDLY_NAME)]);
    assert!(matches!(r.incoming(&set), Incoming::Dataset));
    let mut w = Writer::new();
    w.string("Kirk 的手机");
    assert_eq!(r.answer(&set, Some(&w.into_bytes())).code, response::OK);
    assert_eq!(name(&mut r), "Kirk 的手机");
    assert_eq!(r.answer(&cmd(op::RESET_DEVICE_PROP_VALUE, &[u32::from(device::DEVICE_FRIENDLY_NAME)]), None).code, response::OK);
    assert_eq!(name(&mut r), "Phone");
    let battery = dataset(r.answer(&cmd(op::GET_DEVICE_PROP_DESC, &[u32::from(device::BATTERY_LEVEL)]), None));
    assert_eq!(battery, [0x01, 0x50, 0x02, 0x00, 0, 0, 76, form::RANGE, 0, 100, 1]);
    let kind_of = dataset(r.answer(&cmd(op::GET_DEVICE_PROP_VALUE, &[u32::from(device::PERCEIVED_DEVICE_TYPE)]), None));
    assert_eq!(kind_of, 3u32.to_le_bytes());
    let set_battery = cmd(op::SET_DEVICE_PROP_VALUE, &[u32::from(device::BATTERY_LEVEL)]);
    assert_eq!(r.answer(&set_battery, Some(&[50])).code, response::DEVICE_PROP_NOT_SUPPORTED);
    assert_eq!(r.answer(&cmd(op::GET_DEVICE_PROP_DESC, &[0x5011]), None).code, response::DEVICE_PROP_NOT_SUPPORTED);
}

// dev8: the card in the slot, a storage of its own beside internal storage.

fn card(top: &Path) -> Storage {
    Storage { top: top.to_path_buf(), description: "microSD card".into(), writable: true, leases: None }
}

/// The storage IDs the phone gives.
fn storage_ids(r: &mut Responder) -> Vec<u32> {
    let bytes = dataset(r.answer(&cmd(op::GET_STORAGE_IDS, &[]), None));
    let mut rd = Reader::new(&bytes);
    let n = rd.u32().unwrap();
    (0..n).map(|_| rd.u32().unwrap()).collect()
}

/// The handles in a storage's top folder, or another.
fn listed(r: &mut Responder, id: u32, parent: u32) -> Vec<u32> {
    let bytes = dataset(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[id, 0, parent]), None));
    let mut rd = Reader::new(&bytes);
    let n = rd.u32().unwrap();
    (0..n).map(|_| rd.u32().unwrap()).collect()
}

/// The storage GetObjectInfo says `h` is in.
fn storage_of(r: &mut Responder, h: u32) -> u32 {
    let bytes = dataset(r.answer(&cmd(op::GET_OBJECT_INFO, &[h]), None));
    Reader::new(&bytes).u32().unwrap()
}

/// Send a file into storage `id`'s folder `parent`, as the computer does.
fn send_into(r: &mut Responder, id: u32, parent: u32, name: &str, contents: &[u8]) -> Result<u32, u16> {
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[id, parent]);
    assert!(matches!(r.incoming(&info_cmd), Incoming::Dataset));
    let made = r.answer(&info_cmd, Some(&object_info(format::TEXT, contents.len() as u32, name, "20261021T121500")));
    if made.code != response::OK {
        return Err(made.code);
    }
    assert_eq!(made.params[0], if id == 0 { made.params[0] } else { id }, "made in the storage named");
    let handle = made.params[2];
    let send_cmd = cmd(op::SEND_OBJECT, &[]);
    let Incoming::File { mut file, .. } = r.incoming(&send_cmd) else { panic!("the contents go into a file") };
    file.write_all(contents).unwrap();
    drop(file);
    let done = r.received(&send_cmd, Received::Done(contents.len() as u64)).expect("an answer");
    assert_eq!(done.code, response::OK, "{:?}", done.why);
    Ok(handle)
}

/// Internal storage and the card, each with a folder and a file.
fn two(test: &str) -> (PathBuf, PathBuf, PathBuf) {
    let at = scratch(test);
    let (inner, sd) = (at.join("internal"), at.join("card"));
    fs::create_dir_all(inner.join("DCIM")).unwrap();
    fs::write(inner.join("DCIM/a.jpg"), b"inner photo").unwrap();
    fs::create_dir_all(sd.join("Music")).unwrap();
    fs::write(sd.join("Music/song.mp3"), b"card song").unwrap();
    (at, inner, sd)
}

#[test]
fn the_phone_offers_no_storage_one_or_both_each_by_its_own_id() {
    let (at, inner, sd) = two("ids");
    let mut r = Responder::new(device(), TimeZone::UTC, Arc::default());
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[1]), None).code, response::OK);
    assert!(storage_ids(&mut r).is_empty(), "nothing offered");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[0xFFFF_FFFF, 0, 0xFFFF_FFFF]), None).code, response::INVALID_STORAGE_ID);
    // The card before internal storage opens, as before the PIN.
    assert_eq!(r.offer(Slot::Card, Some(card(&sd))).unwrap(), [Event { code: event::STORE_ADDED, param: CARD_ID }]);
    assert_eq!(storage_ids(&mut r), [CARD_ID]);
    let song_folder = listed(&mut r, CARD_ID, 0xFFFF_FFFF);
    assert_eq!(song_folder.len(), 1);
    assert_eq!(r.answer(&cmd(op::GET_STORAGE_INFO, &[STORAGE_ID]), None).code, response::INVALID_STORAGE_ID, "internal storage stays closed");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[STORAGE_ID, 0, 0xFFFF_FFFF]), None).code, response::INVALID_STORAGE_ID);
    // Internal storage joins in the same session, the card's handles kept.
    assert_eq!(r.offer(Slot::Internal, Some(storage(&inner))).unwrap(), [Event { code: event::STORE_ADDED, param: STORAGE_ID }]);
    assert_eq!(storage_ids(&mut r), [STORAGE_ID, CARD_ID], "internal storage first");
    assert_eq!(listed(&mut r, CARD_ID, 0xFFFF_FFFF), song_folder);
    assert_eq!(listed(&mut r, 0xFFFF_FFFF, 0xFFFF_FFFF).len(), 2, "both tops");
    let info = |r: &mut Responder, id: u32| {
        let bytes = dataset(r.answer(&cmd(op::GET_STORAGE_INFO, &[id]), None));
        let mut rd = Reader::new(&bytes);
        let head = (rd.u16().unwrap(), rd.u16().unwrap(), rd.u16().unwrap());
        let (total, free) = (rd.u64().unwrap(), rd.u64().unwrap());
        rd.u32().unwrap();
        (head, total >= free && total > 0, rd.string().unwrap())
    };
    assert_eq!(info(&mut r, STORAGE_ID), ((storage::FIXED_RAM, storage::HIERARCHICAL, storage::READ_WRITE), true, "内部共享存储空间".into()));
    assert_eq!(info(&mut r, CARD_ID), ((storage::REMOVABLE_RAM, storage::HIERARCHICAL, storage::READ_WRITE), true, "microSD card".into()));
    for id in [0, 0xFFFF_FFFF, 0x0003_0001] {
        assert_eq!(r.answer(&cmd(op::GET_STORAGE_INFO, &[id]), None).code, response::INVALID_STORAGE_ID, "{id:#x}");
    }
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn every_handle_is_of_one_storage_and_none_is_given_again() {
    let (at, inner, sd) = two("handles");
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let dcim = find(&mut r, 0xFFFF_FFFF, "DCIM");
    let music = find(&mut r, 0xFFFF_FFFF, "Music");
    let photo = listed(&mut r, STORAGE_ID, dcim)[0];
    let song = listed(&mut r, CARD_ID, music)[0];
    let all = [dcim, music, photo, song];
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), 4, "no two alike: {all:?}");
    assert_eq!((storage_of(&mut r, photo), storage_of(&mut r, song)), (STORAGE_ID, CARD_ID));
    let prop = |r: &mut Responder, h: u32| {
        let bytes = dataset(r.answer(&cmd(op::GET_OBJECT_PROP_VALUE, &[h, u32::from(prop::STORAGE_ID)]), None));
        Reader::new(&bytes).u32().unwrap()
    };
    assert_eq!((prop(&mut r, dcim), prop(&mut r, music)), (STORAGE_ID, CARD_ID));
    // Asked of one storage, an object of the other is refused.
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[CARD_ID, 0, dcim]), None).code, response::INVALID_PARENT_OBJECT);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_HANDLES, &[STORAGE_ID, 0, music]), None).code, response::INVALID_PARENT_OBJECT);
    assert_eq!(listed(&mut r, 0xFFFF_FFFF, music), [song], "every storage takes either");
    // The card taken back and offered again: its old handles name nothing,
    // even where the same files are there; internal storage's stay.
    assert_eq!(r.offer(Slot::Card, None).unwrap(), [Event { code: event::STORE_REMOVED, param: CARD_ID }]);
    for h in [music, song] {
        assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[h]), None).code, response::INVALID_OBJECT_HANDLE);
        assert_eq!(r.answer(&cmd(op::DELETE_OBJECT, &[h]), None).code, response::INVALID_OBJECT_HANDLE);
    }
    assert_eq!(info(&mut r, photo).name, "a.jpg", "the other storage goes on");
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let again = find(&mut r, 0xFFFF_FFFF, "Music");
    assert!(!all.contains(&again), "a new handle: {again}");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[music]), None).code, response::INVALID_OBJECT_HANDLE);
    assert!(sd.join("Music/song.mp3").exists(), "nothing was deleted through a stale handle");
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn files_are_written_read_renamed_and_deleted_in_either_storage() {
    let (at, inner, sd) = two("both-work");
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    for (id, top) in [(STORAGE_ID, &inner), (CARD_ID, &sd)] {
        let h = send_into(&mut r, id, 0xFFFF_FFFF, "new.txt", b"written").unwrap();
        assert_eq!(fs::read(top.join("new.txt")).unwrap(), b"written");
        assert_eq!(storage_of(&mut r, h), id);
        let got = r.answer(&cmd(op::GET_OBJECT, &[h]), None);
        let Some(Outgoing::File { length, .. }) = got.data else { panic!("a file goes") };
        assert_eq!(length, 7);
        let c = cmd(op::SET_OBJECT_PROP_VALUE, &[h, u32::from(prop::OBJECT_FILE_NAME)]);
        let mut w = Writer::new();
        w.string("renamed.txt");
        assert_eq!(r.answer(&c, Some(&w.into_bytes())).code, response::OK);
        assert!(top.join("renamed.txt").exists() && !top.join("new.txt").exists());
        let folder = r.answer(&cmd(op::SEND_OBJECT_INFO, &[id, 0xFFFF_FFFF]), Some(&object_info(format::ASSOCIATION, 0, "Made", "")));
        assert_eq!(folder.code, response::OK);
        assert!(top.join("Made").is_dir());
        assert_eq!(r.answer(&cmd(op::DELETE_OBJECT, &[h]), None).code, response::OK);
        assert!(!top.join("renamed.txt").exists());
    }
    // A folder of one storage is no place for a file sent to the other.
    let dcim = find(&mut r, 0xFFFF_FFFF, "DCIM");
    assert_eq!(send_into(&mut r, CARD_ID, dcim, "x.txt", b"x"), Err(response::INVALID_PARENT_OBJECT));
    assert!(!inner.join("DCIM/x.txt").exists() && !sd.join("x.txt").exists());
    // Named by its folder alone, a file goes where the folder is.
    let music = find(&mut r, 0xFFFF_FFFF, "Music");
    let h = send_into(&mut r, 0, music, "by-folder.txt", b"f").unwrap();
    assert_eq!((storage_of(&mut r, h), sd.join("Music/by-folder.txt").exists()), (CARD_ID, true));
    assert_eq!(send_into(&mut r, 0xFFFF_FFFF, 0xFFFF_FFFF, "nowhere.txt", b"n"), Err(response::INVALID_STORAGE_ID));
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn objects_move_and_are_copied_between_the_storages() {
    let (at, inner, sd) = two("across");
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let (dcim, music) = (find(&mut r, 0xFFFF_FFFF, "DCIM"), find(&mut r, 0xFFFF_FFFF, "Music"));
    let photo = listed(&mut r, STORAGE_ID, dcim)[0];
    // Copied onto the card: a new object there, the first stays.
    let copied = r.answer(&cmd(op::COPY_OBJECT, &[photo, CARD_ID, music]), None);
    assert_eq!(copied.code, response::OK, "{:?}", copied.why);
    let copy = copied.params[0];
    assert_eq!((storage_of(&mut r, copy), fs::read(sd.join("Music/a.jpg")).unwrap()), (CARD_ID, b"inner photo".to_vec()));
    assert_eq!(storage_of(&mut r, photo), STORAGE_ID);
    // Moved off the card into internal storage, keeping its handle.
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[copy, STORAGE_ID, 0]), None).code, response::OK);
    assert!(inner.join("a.jpg").exists() && !sd.join("Music/a.jpg").exists());
    assert_eq!(storage_of(&mut r, copy), STORAGE_ID);
    assert_eq!(info(&mut r, copy).parent, 0);
    assert!(listed(&mut r, STORAGE_ID, 0xFFFF_FFFF).contains(&copy));
    assert!(!listed(&mut r, CARD_ID, music).contains(&copy));
    // A folder moved onto the card, what it holds read there anew.
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[dcim, CARD_ID, 0]), None).code, response::OK);
    assert!(sd.join("DCIM/a.jpg").exists() && !inner.join("DCIM").exists());
    assert_eq!(storage_of(&mut r, dcim), CARD_ID);
    let inside = listed(&mut r, CARD_ID, dcim);
    assert_eq!(inside.len(), 1);
    assert_eq!(storage_of(&mut r, inside[0]), CARD_ID);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[photo]), None).code, response::INVALID_OBJECT_HANDLE, "what it held was read anew");
    // A parent in one storage named with the other's ID is refused.
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[copy, STORAGE_ID, dcim]), None).code, response::INVALID_PARENT_OBJECT);
    assert_eq!(r.answer(&cmd(op::COPY_OBJECT, &[copy, 0x0003_0001, 0]), None).code, response::INVALID_STORAGE_ID);
    // Nothing of the card is left on a card taken back.
    r.offer(Slot::Card, None).unwrap();
    assert_eq!(r.answer(&cmd(op::COPY_OBJECT, &[copy, CARD_ID, 0]), None).code, response::INVALID_STORAGE_ID);
    assert_eq!(r.answer(&cmd(op::MOVE_OBJECT, &[dcim, STORAGE_ID, 0]), None).code, response::INVALID_OBJECT_HANDLE);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn a_card_offered_to_be_read_is_read_and_never_written() {
    let (at, inner, sd) = two("read-only");
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(Storage { writable: false, ..card(&sd) })).unwrap();
    let bytes = dataset(r.answer(&cmd(op::GET_STORAGE_INFO, &[CARD_ID]), None));
    let mut rd = Reader::new(&bytes);
    assert_eq!((rd.u16(), rd.u16(), rd.u16()), (Some(storage::REMOVABLE_RAM), Some(storage::HIERARCHICAL), Some(storage::READ_ONLY_WITHOUT_DELETE)));
    let music = find(&mut r, 0xFFFF_FFFF, "Music");
    let song = listed(&mut r, CARD_ID, music)[0];
    assert!(matches!(r.answer(&cmd(op::GET_OBJECT, &[song]), None).data, Some(Outgoing::File { .. })), "read");
    let dcim = find(&mut r, 0xFFFF_FFFF, "DCIM");
    let photo = listed(&mut r, STORAGE_ID, dcim)[0];
    let mut w = Writer::new();
    w.string("other.mp3");
    let refused = [
        r.answer(&cmd(op::DELETE_OBJECT, &[song]), None).code,
        r.answer(&cmd(op::SET_OBJECT_PROP_VALUE, &[song, u32::from(prop::OBJECT_FILE_NAME)]), Some(&w.into_bytes())).code,
        r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[song]), None).code,
        r.answer(&cmd(op::MOVE_OBJECT, &[song, STORAGE_ID, 0]), None).code,
        r.answer(&cmd(op::MOVE_OBJECT, &[photo, CARD_ID, 0]), None).code,
        r.answer(&cmd(op::COPY_OBJECT, &[photo, CARD_ID, 0]), None).code,
        send_into(&mut r, CARD_ID, 0xFFFF_FFFF, "x.txt", b"x").unwrap_err(),
    ];
    assert_eq!(refused, [response::STORE_READ_ONLY; 7]);
    assert_eq!(fs::read(sd.join("Music/song.mp3")).unwrap(), b"card song");
    assert!(!sd.join("x.txt").exists() && !sd.join("a.jpg").exists() && inner.join("DCIM/a.jpg").exists());
    // Copied off it into internal storage, it is only read.
    assert_eq!(r.answer(&cmd(op::COPY_OBJECT, &[song, STORAGE_ID, 0]), None).code, response::OK);
    assert_eq!(fs::read(inner.join("song.mp3")).unwrap(), b"card song");
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn taking_one_storage_back_leaves_the_other_and_its_work_in_it() {
    let (at, inner, sd) = two("one-back");
    fs::write(inner.join("doc.txt"), b"abcdef").unwrap();
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let doc = find(&mut r, 0xFFFF_FFFF, "doc.txt");
    assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[doc]), None).code, response::OK);
    // A file of the card's half sent.
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[CARD_ID, 0xFFFF_FFFF]);
    assert_eq!(r.answer(&info_cmd, Some(&object_info(format::TEXT, 4, "half.txt", ""))).code, response::OK);
    assert_eq!(r.offer(Slot::Card, None).unwrap(), [Event { code: event::STORE_REMOVED, param: CARD_ID }]);
    assert!(matches!(r.incoming(&cmd(op::SEND_OBJECT, &[])), Incoming::Refused(_)), "the card's file waits no more");
    assert!(!sd.join("half.txt").exists(), "and is not left behind (dev8.3)");
    let partial = cmd(op::SEND_PARTIAL_OBJECT, &[doc, 0, 0, 2]);
    assert!(matches!(r.incoming(&partial), Incoming::File { .. }), "internal storage's edit goes on");
    assert_eq!(r.answer(&cmd(op::END_EDIT_OBJECT, &[doc]), None).code, response::OK);
    // And the other way round.
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let music = find(&mut r, 0xFFFF_FFFF, "Music");
    let song = listed(&mut r, CARD_ID, music)[0];
    assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[song]), None).code, response::OK);
    assert_eq!(r.offer(Slot::Internal, None).unwrap(), [Event { code: event::STORE_REMOVED, param: STORAGE_ID }]);
    assert!(matches!(r.incoming(&cmd(op::SEND_PARTIAL_OBJECT, &[song, 0, 0, 1])), Incoming::File { .. }));
    assert_eq!(storage_ids(&mut r), [CARD_ID]);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn each_command_is_known_by_the_storages_it_touches() {
    let (at, inner, sd) = two("touches");
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let (dcim, music) = (find(&mut r, 0xFFFF_FFFF, "DCIM"), find(&mut r, 0xFFFF_FFFF, "Music"));
    let song = listed(&mut r, CARD_ID, music)[0];
    let touches = |r: &Responder, code: u16, params: &[u32]| r.touches(&cmd(code, params));
    assert_eq!(touches(&r, op::GET_OBJECT, &[song]), [Slot::Card]);
    assert_eq!(touches(&r, op::GET_PARTIAL_OBJECT_64, &[dcim, 0, 0, 10]), [Slot::Internal]);
    assert_eq!(touches(&r, op::COPY_OBJECT, &[song, STORAGE_ID, 0]), [Slot::Internal, Slot::Card]);
    assert_eq!(touches(&r, op::MOVE_OBJECT, &[song, CARD_ID, 0]), [Slot::Card]);
    assert_eq!(touches(&r, op::SEND_OBJECT_INFO, &[CARD_ID, 0xFFFF_FFFF]), [Slot::Card]);
    assert_eq!(touches(&r, op::GET_OBJECT_HANDLES, &[0xFFFF_FFFF, 0, 0]), [Slot::Internal, Slot::Card]);
    assert_eq!(touches(&r, op::GET_OBJECT_PROP_LIST, &[0xFFFF_FFFF, 0, 0xFFFF_FFFF, 0, 0xFFFF_FFFF]), [Slot::Internal, Slot::Card]);
    assert!(touches(&r, op::GET_DEVICE_PROP_VALUE, &[u32::from(device::BATTERY_LEVEL)]).is_empty());
    assert!(touches(&r, op::GET_OBJECT, &[0x7777_7777]).is_empty(), "a handle of no storage");
    let stops = Stops::default();
    stops.want(Slot::Card);
    let (inner_stop, card_stop, across) = (stops.of(&[Slot::Internal]), stops.of(&[Slot::Card]), stops.of(&[Slot::Internal, Slot::Card]));
    assert_eq!(
        (inner_stop.load(Ordering::Relaxed), card_stop.load(Ordering::Relaxed), across.load(Ordering::Relaxed)),
        (false, true, true),
        "work in internal storage goes on as the card is wanted back; work across both stops"
    );
    stops.given(Slot::Card);
    stops.settled();
    assert!(!stops.of(&[Slot::Card]).load(Ordering::Relaxed) && !stops.of(&[Slot::Internal, Slot::Card]).load(Ordering::Relaxed));
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn changes_made_outside_are_told_for_the_storage_they_are_in() {
    let (at, inner, sd) = two("outside");
    let mut r = open(&inner);
    r.offer(Slot::Card, Some(card(&sd))).unwrap();
    let music = find(&mut r, 0xFFFF_FFFF, "Music");
    let dcim = find(&mut r, 0xFFFF_FFFF, "DCIM");
    listed(&mut r, CARD_ID, music);
    listed(&mut r, STORAGE_ID, dcim);
    assert_eq!(r.fds().len(), 2, "both storages are followed");
    // A backup written into the card and a file put into internal storage
    // by others, as Skyward's own work or the file manager does.
    fs::write(sd.join("Music/new.mp3"), b"new").unwrap();
    fs::remove_file(inner.join("DCIM/a.jpg")).unwrap();
    let told = r.changes();
    let added: Vec<u32> = told.iter().filter(|e| e.code == event::OBJECT_ADDED).map(|e| e.param).collect();
    let removed: Vec<u32> = told.iter().filter(|e| e.code == event::OBJECT_REMOVED).map(|e| e.param).collect();
    assert_eq!((added.len(), removed.len()), (1, 1), "{told:?}");
    assert_eq!(storage_of(&mut r, added[0]), CARD_ID);
    assert_eq!(info(&mut r, added[0]).name, "new.mp3");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[removed[0]]), None).code, response::INVALID_OBJECT_HANDLE);
    fs::remove_dir_all(&at).unwrap();
}

#[test]
fn a_transfer_breaks_off_only_for_its_own_storage_or_the_thread_stopping() {
    use super::breaks_off;
    let card = [Slot::Card];
    assert!(!breaks_off([Slot::Internal], false, &card), "internal storage taken back, a card transfer goes on");
    assert!(breaks_off([Slot::Card], false, &card), "the card taken back, its transfer breaks off");
    assert!(breaks_off([], true, &card), "the thread stopping breaks off any");
    assert!(breaks_off([Slot::Internal], false, &[Slot::Internal, Slot::Card]), "a copy across breaks off for either");
    assert!(!breaks_off([Slot::Card], false, &[]), "a command of no storage goes on");
}

// dev8.1: the card is writable while a session of the computer's writes to
// it, not while it is only offered.

/// A filesystem's turns between read-only and writable, as `Writers`
/// asks for them, without the kernel: `fail` turns refuse.
struct Turns {
    log: Arc<std::sync::Mutex<Vec<String>>>,
    fail: bool,
    faults: Arc<Faults>,
}

/// Turns to fail as a test says (dev8.2): writing out, or turning
/// read-only.
#[derive(Default)]
struct Faults {
    sync: std::sync::atomic::AtomicBool,
    read_only: std::sync::atomic::AtomicBool,
}

impl Faults {
    fn set(&self, sync: bool, read_only: bool) {
        self.sync.store(sync, std::sync::atomic::Ordering::Relaxed);
        self.read_only.store(read_only, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The files under `top` this process has open to be written, as the
/// kernel lists them: what keeps a filesystem from turning read-only, and
/// what writing out cannot reach (dev8.3).
fn open_for_writing(top: &Path) -> Vec<PathBuf> {
    let top = fs::canonicalize(top).unwrap();
    let mut open = Vec::new();
    for fd in fs::read_dir("/proc/self/fd").unwrap().flatten() {
        let Ok(target) = fs::read_link(fd.path()) else { continue };
        if !target.starts_with(&top) {
            continue;
        }
        let Ok(info) = fs::read_to_string(Path::new("/proc/self/fdinfo").join(fd.file_name())) else { continue };
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).map(|f| u32::from_str_radix(f.trim(), 8).unwrap()).unwrap();
        if flags & (libc::O_WRONLY | libc::O_RDWR) as u32 != 0 {
            open.push(target);
        }
    }
    open
}

impl skyward_block::writers::Remount for Turns {
    fn remount(&self, at: &Path, writable: bool) -> anyhow::Result<()> {
        if !writable {
            for file in open_for_writing(at) {
                self.log.lock().unwrap().push(format!("open at ro: {}", file.display()));
            }
        }
        if self.fail || (!writable && self.faults.read_only.load(std::sync::atomic::Ordering::Relaxed)) {
            anyhow::bail!("Read-only file system (os error 30)");
        }
        self.log.lock().unwrap().push(if writable { "rw" } else { "ro" }.into());
        Ok(())
    }
    fn sync(&self, at: &Path) -> anyhow::Result<()> {
        for file in open_for_writing(at) {
            self.log.lock().unwrap().push(format!("open at sync: {}", file.display()));
        }
        if self.faults.sync.load(std::sync::atomic::Ordering::Relaxed) {
            anyhow::bail!("Input/output error (os error 5)");
        }
        self.log.lock().unwrap().push("sync".into());
        Ok(())
    }
    fn unmount(&self, _: &Path) -> anyhow::Result<()> {
        self.log.lock().unwrap().push("umount".into());
        Ok(())
    }
}

/// The card's writers, shown read-only, and what they turned it.
fn lent(sd: &Path, fail: bool) -> (Arc<Writers>, Arc<std::sync::Mutex<Vec<String>>>) {
    let (w, log, _) = lent_faulty(sd, fail);
    (w, log)
}

/// The card's writers, with what turns are to fail.
fn lent_faulty(sd: &Path, fail: bool) -> (Arc<Writers>, TurnLog, Arc<Faults>) {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let faults = Arc::new(Faults::default());
    let w = Writers::new(sd, "card", Box::new(Turns { log: log.clone(), fail, faults: faults.clone() }), Box::new(|_: &str| {}));
    w.shown(false);
    (w, log, faults)
}

#[test]
fn the_card_is_writable_from_a_session_s_first_write_to_its_end_and_no_longer() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (w, log) = lent(&sd, false);
    let mut r = open(&top);
    r.offer(Slot::Card, Some(Storage { leases: Some(Leases(w.clone())), ..card(&sd) })).unwrap();
    fs::write(sd.join("old.txt"), b"old").unwrap();
    // Reading takes nothing.
    let old = find(&mut r, PARENT_ROOT, "old.txt");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[old]), None).code, response::OK);
    assert!(log.lock().unwrap().is_empty() && !r.leased(Slot::Card), "a session that reads leaves the card read-only");
    // The first write makes it writable, once for the session.
    for k in 0..5 {
        send_into(&mut r, CARD_ID, PARENT_ROOT, &format!("new{k}.txt"), b"new").unwrap();
    }
    let renamed = find(&mut r, PARENT_ROOT, "new0.txt");
    assert_eq!(r.answer(&cmd(op::DELETE_OBJECT, &[renamed]), None).code, response::OK);
    assert_eq!(*log.lock().unwrap(), ["rw"], "one turn for the session's writing, not one a command");
    assert!(r.leased(Slot::Card) && w.standing().writers == ["file transfer"]);
    // The computer's eject ends the session: written out, read-only again.
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK);
    assert_eq!(*log.lock().unwrap(), ["rw", "sync", "ro"]);
    assert!(!r.leased(Slot::Card) && w.standing().writers.is_empty() && !w.standing().writable);
    // The next session writes again; the cable pulled out ends it as well.
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[2]), None).code, response::OK);
    send_into(&mut r, CARD_ID, PARENT_ROOT, "again.txt", b"again").unwrap();
    r.disconnected();
    assert_eq!(*log.lock().unwrap(), ["rw", "sync", "ro", "rw", "sync", "ro"]);
    // Writing in internal storage takes no lease on the card.
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[3]), None).code, response::OK);
    send_into(&mut r, STORAGE_ID, PARENT_ROOT, "inside.txt", b"in").unwrap();
    assert_eq!(log.lock().unwrap().len(), 6);
    // Another writer keeps the card writable past the session's end.
    let backup = w.acquire("backup").unwrap();
    send_into(&mut r, CARD_ID, PARENT_ROOT, "beside.txt", b"x").unwrap();
    r.disconnected();
    assert!(w.standing().writable && w.standing().writers == ["backup"], "the backup still writes");
    drop(backup);
    assert!(!w.standing().writable);
}

#[test]
fn a_card_that_cannot_be_made_writable_refuses_the_computer_s_writing_and_says_why() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (w, _) = lent(&sd, true);
    let mut r = open(&top);
    r.offer(Slot::Card, Some(Storage { leases: Some(Leases(w)), ..card(&sd) })).unwrap();
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[CARD_ID, PARENT_ROOT]);
    let reply = r.answer(&info_cmd, Some(&object_info(format::TEXT, 3, "x.txt", "20261021T121500")));
    assert_eq!(reply.code, response::STORE_READ_ONLY);
    assert!(reply.why.as_deref().is_some_and(|w| w.contains("writable for file transfer")), "{:?}", reply.why);
    assert!(!sd.join("x.txt").exists() && !r.leased(Slot::Card));
}

#[test]
fn a_card_made_read_only_in_place_keeps_its_handles_and_refuses_writing_on_the_phone() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (w, log) = lent(&sd, false);
    let mut r = open(&top);
    let lent_card = Storage { leases: Some(Leases(w.clone())), ..card(&sd) };
    r.offer(Slot::Card, Some(lent_card.clone())).unwrap();
    let h = send_into(&mut r, CARD_ID, PARENT_ROOT, "kept.txt", b"kept").unwrap();
    // A file being edited when the work begins.
    assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[h]), None).code, response::OK);
    let before = listed(&mut r, CARD_ID, PARENT_ROOT);
    let told = r.offer(Slot::Card, Some(Storage { writable: false, ..lent_card.clone() })).unwrap();
    assert_eq!(told, [Event { code: event::STORE_INFO_CHANGED, param: CARD_ID }], "the computer is told to read the storage's info again");
    assert_eq!(*log.lock().unwrap(), ["rw", "sync", "ro"], "the computer's lease went: written out, read-only");
    assert!(before.contains(&h));
    assert_eq!(listed(&mut r, CARD_ID, PARENT_ROOT), before, "the same handles");
    assert_eq!(r.answer(&cmd(op::GET_OBJECT, &[h]), None).code, response::OK, "read as before");
    for refused in [
        r.answer(&cmd(op::DELETE_OBJECT, &[h]), None).code,
        r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[h]), None).code,
        r.answer(&cmd(op::MOVE_OBJECT, &[h, STORAGE_ID, PARENT_ROOT]), None).code,
        send_into(&mut r, CARD_ID, PARENT_ROOT, "new.txt", b"n").unwrap_err(),
    ] {
        assert_eq!(refused, response::STORE_READ_ONLY);
    }
    assert!(sd.join("kept.txt").exists() && !sd.join("new.txt").exists());
    // Writable again, the next write leases it again.
    assert!(r.offer(Slot::Card, Some(lent_card)).unwrap().len() == 1);
    send_into(&mut r, CARD_ID, PARENT_ROOT, "after.txt", b"a").unwrap();
    assert_eq!(*log.lock().unwrap(), ["rw", "sync", "ro", "rw"]);
}


/// A folder of the test's own, made unique under `TMPDIR` and taken away
/// with everything in it as the test ends, however it ends: nothing else.
fn tempdir() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("skyward-mtp-").tempdir().unwrap()
}

/// Internal storage and a card side by side in `at`, as `two` makes them.
fn two_in(at: &Path) -> (PathBuf, PathBuf) {
    let (inner, sd) = (at.join("internal"), at.join("card"));
    fs::create_dir_all(inner.join("DCIM")).unwrap();
    fs::write(inner.join("DCIM/a.jpg"), b"inner photo").unwrap();
    fs::create_dir_all(sd.join("Music")).unwrap();
    fs::write(sd.join("Music/song.mp3"), b"card song").unwrap();
    (inner, sd)
}

// dev8.2: the end of a session is answered only once what it wrote went out
// and the card is read-only again, or with an error saying which failed.

/// What the card's turns were, as a test reads them.
type TurnLog = Arc<std::sync::Mutex<Vec<String>>>;

/// A card lent to file transfer in a session that wrote to it.
fn written(top: &Path, sd: &Path) -> (Responder, Arc<Writers>, TurnLog, Arc<Faults>) {
    let (w, log, faults) = lent_faulty(sd, false);
    let mut r = open(top);
    r.offer(Slot::Card, Some(Storage { leases: Some(Leases(w.clone())), ..card(sd) })).unwrap();
    send_into(&mut r, CARD_ID, PARENT_ROOT, "copied.txt", b"copied").unwrap();
    assert_eq!(log.lock().unwrap().as_slice(), ["rw"]);
    (r, w, log, faults)
}

#[test]
fn the_end_of_a_session_is_answered_with_an_error_where_what_it_wrote_could_not_go_out() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, w, log, faults) = written(&top, &sd);
    faults.set(true, false);
    let reply = r.answer(&cmd(op::CLOSE_SESSION, &[]), None);
    assert_eq!(reply.code, response::GENERAL_ERROR, "no false word of a safe end");
    let why = reply.why.unwrap();
    assert!(why.contains("write out what was written: Input/output error") && !why.contains("make it read-only"), "{why}");
    assert_eq!(log.lock().unwrap().as_slice(), ["rw", "ro"], "made read-only all the same");
    assert!(w.standing().writers.is_empty() && !r.leased(Slot::Card), "the session holds nothing");
    assert_eq!(w.take_alerts().len(), 1, "the phone has it to tell the user");
    // The session is over; the next one works.
    faults.set(false, false);
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[2]), None).code, response::OK);
    send_into(&mut r, CARD_ID, PARENT_ROOT, "again.txt", b"again").unwrap();
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK);
}

#[test]
fn the_end_of_a_session_says_apart_a_card_left_writable_and_the_next_session_finishes_the_job() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, w, log, faults) = written(&top, &sd);
    faults.set(false, true);
    let reply = r.answer(&cmd(op::CLOSE_SESSION, &[]), None);
    assert_eq!(reply.code, response::GENERAL_ERROR);
    let why = reply.why.unwrap();
    assert!(why.contains("make it read-only: Read-only file system") && !why.contains("write out"), "{why}");
    assert!(w.standing().writable && w.standing().writers.is_empty(), "left writable, held by nobody");
    // Connected again: writing goes on without another turn, and once the
    // card turns read-only again the end is answered well.
    assert_eq!(r.answer(&cmd(op::OPEN_SESSION, &[2]), None).code, response::OK);
    send_into(&mut r, CARD_ID, PARENT_ROOT, "again.txt", b"again").unwrap();
    faults.set(false, false);
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK);
    assert_eq!(log.lock().unwrap().as_slice(), ["rw", "sync", "sync", "ro"]);
    assert!(!w.standing().writable);
}

#[test]
fn a_cable_pulled_out_lets_the_card_go_and_tells_the_phone_what_failed() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, w, _, faults) = written(&top, &sd);
    faults.set(true, false);
    r.disconnected();
    let unrested = r.take_unrested();
    assert!(unrested.len() == 1 && unrested[0].contains("write out what was written"), "{unrested:?}");
    assert!(w.standing().writers.is_empty(), "no lease is left behind");
    assert!(r.take_unrested().is_empty(), "told once");
    assert_eq!(w.take_alerts().len(), 1);
}

#[test]
fn the_end_of_a_session_leaves_the_card_writable_for_another_writer_and_fails_nothing() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, w, log, faults) = written(&top, &sd);
    let backup = w.acquire("backup").unwrap();
    faults.set(true, true);
    assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK);
    assert!(w.standing().writable && w.standing().writers == ["backup"]);
    assert_eq!(log.lock().unwrap().as_slice(), ["rw"], "nothing is tried while the backup writes");
    faults.set(false, false);
    assert!(backup.end().is_ok());
}

#[test]
fn work_taking_the_card_hears_when_the_computer_s_writing_could_not_be_let_rest() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    // Taken back whole, as for a backup to the card.
    let (mut r, w, _, faults) = written(&top, &sd);
    faults.set(false, true);
    r.offer(Slot::Card, None).unwrap();
    let unrested = r.take_unrested();
    assert!(unrested.len() == 1 && unrested[0].contains("make it read-only"), "the work is told: {unrested:?}");
    assert!(w.standing().writers.is_empty());
    // Made read-only in place, as for a restore reading the card.
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, w, _, faults) = written(&top, &sd);
    faults.set(true, false);
    let storage = Storage { leases: Some(Leases(w.clone())), writable: false, ..card(&sd) };
    r.offer(Slot::Card, Some(storage)).unwrap();
    assert!(r.take_unrested()[0].contains("write out"));
    assert!(w.standing().writers.is_empty() && !w.standing().writable);
}

// dev8.3: nothing the computer has open to write in a storage is left open
// as its lease goes, and a file it announced and never sent is not left
// behind.

/// SendObjectInfo for `name` in the card's top, with no SendObject after
/// it: the computer's handle of the file made.
fn announce(r: &mut Responder, name: &str) -> u32 {
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[CARD_ID, PARENT_ROOT]);
    assert!(matches!(r.incoming(&info_cmd), Incoming::Dataset));
    let made = r.answer(&info_cmd, Some(&object_info(format::TEXT, 4, name, "20261021T121500")));
    assert_eq!(made.code, response::OK, "{:?}", made.why);
    made.params[2]
}

#[test]
fn a_storage_made_read_only_has_the_computer_s_files_closed_before_its_lease_goes() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, w, log, _) = written(&top, &sd);
    let lent_card = Storage { leases: Some(Leases(w.clone())), ..card(&sd) };
    // A file being edited, and one announced whose contents have not come,
    // as the phone takes the card to be read only, as for a check of a
    // backup on it.
    let copied = find(&mut r, PARENT_ROOT, "copied.txt");
    assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[copied]), None).code, response::OK);
    let announced = announce(&mut r, "half.txt");
    assert!(sd.join("half.txt").exists());
    let told = r.offer(Slot::Card, Some(Storage { writable: false, ..lent_card })).unwrap();
    assert_eq!(log.lock().unwrap().as_slice(), ["rw", "sync", "ro"], "nothing was open as it was written out and made read-only");
    assert!(r.take_unrested().is_empty());
    assert!(!sd.join("half.txt").exists(), "the file never sent is not left behind");
    assert_eq!(fs::read(sd.join("copied.txt")).unwrap(), b"copied", "what was edited stays");
    assert_eq!(
        told,
        [Event { code: event::OBJECT_REMOVED, param: announced }, Event { code: event::STORE_INFO_CHANGED, param: CARD_ID }],
        "the computer hears the object it announced is gone"
    );
    // Its SendObject finds nothing to fill.
    let Incoming::Refused(reply) = r.incoming(&cmd(op::SEND_OBJECT, &[])) else { panic!("refused") };
    assert_eq!(reply.code, response::NO_VALID_OBJECT_INFO);
}

#[test]
fn every_way_a_lease_goes_closes_the_computer_s_files_first() {
    // Taken back whole (a backup to the card), the session closed (the
    // computer's eject), the cable pulled out, and the card made read-only.
    for way in ["away", "close", "cable", "read"] {
        let dir = tempdir();
        let (top, sd) = two_in(dir.path());
        let (mut r, w, log, _) = written(&top, &sd);
        let copied = find(&mut r, PARENT_ROOT, "copied.txt");
        assert_eq!(r.answer(&cmd(op::BEGIN_EDIT_OBJECT, &[copied]), None).code, response::OK);
        // A chunk sent into the file being edited.
        let partial = cmd(op::SEND_PARTIAL_OBJECT, &[copied, 6, 0, 3]);
        let Incoming::File { file, offset, .. } = r.incoming(&partial) else { panic!("the chunk goes into the file") };
        file.write_all_at(b"!!!", offset).unwrap();
        drop(file);
        assert_eq!(r.received(&partial, Received::Done(3)).unwrap().code, response::OK);
        announce(&mut r, "half.txt");
        match way {
            "away" => drop(r.offer(Slot::Card, None).unwrap()),
            "close" => assert_eq!(r.answer(&cmd(op::CLOSE_SESSION, &[]), None).code, response::OK),
            "cable" => r.disconnected(),
            _ => drop(r.offer(Slot::Card, Some(Storage { leases: Some(Leases(w.clone())), writable: false, ..card(&sd) })).unwrap()),
        }
        assert_eq!(log.lock().unwrap().as_slice(), ["rw", "sync", "ro"], "{way}");
        assert!(r.take_unrested().is_empty() && r.take_notes().is_empty(), "{way}");
        assert!(!sd.join("half.txt").exists(), "{way}: the file never sent is gone");
        assert_eq!(fs::read(sd.join("copied.txt")).unwrap(), b"copied!!!", "{way}: what was written stays");
        assert!(w.standing().writers.is_empty() && !w.standing().writable, "{way}");
    }
}

#[test]
fn a_file_announced_and_then_left_for_another_command_goes_and_the_computer_is_told() {
    let dir = tempdir();
    let (top, sd) = two_in(dir.path());
    let (mut r, _, _, _) = written(&top, &sd);
    let announced = announce(&mut r, "half.txt");
    let other = cmd(op::GET_STORAGE_IDS, &[]);
    assert!(matches!(r.incoming(&other), Incoming::None));
    assert!(!sd.join("half.txt").exists());
    assert_eq!(r.take_events(), [Event { code: event::OBJECT_REMOVED, param: announced }]);
    assert_eq!(r.answer(&cmd(op::GET_OBJECT_INFO, &[announced]), None).code, response::INVALID_OBJECT_HANDLE);
    // A folder SendObjectInfo makes needs nothing sent, and stays.
    let info_cmd = cmd(op::SEND_OBJECT_INFO, &[CARD_ID, PARENT_ROOT]);
    assert!(matches!(r.incoming(&info_cmd), Incoming::Dataset));
    assert_eq!(r.answer(&info_cmd, Some(&object_info(format::ASSOCIATION, 0, "Photos", "20261021T121500"))).code, response::OK);
    assert!(matches!(r.incoming(&other), Incoming::None));
    assert!(sd.join("Photos").is_dir() && r.take_events().is_empty());
}
