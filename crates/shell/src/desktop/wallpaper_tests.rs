use super::*;
use crate::Picture;

fn render(width: i32, height: i32, check: impl FnOnce(HDC, *mut u8)) {
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let mut address = std::ptr::null_mut();
        let bitmap =
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut address, None, 0).unwrap();
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        check(dc, address.cast());
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
    }
}

fn native_scene() -> (Scene, Rect, [Monitor; 3]) {
    let image = Picture {
        width: 2,
        height: 2,
        pixels: [50, 130, 190, 255].repeat(4).into(),
    };
    let scene = Scene(image.to_png().unwrap().leak());
    let span = Rect::new(-160, 0, 480, 90);
    let panels = [-160, 0, 160].map(|left| {
        let area = Rect::new(left, 0, 160, 90);
        Monitor {
            area,
            work: area,
            name: left.to_string(),
            handle: 0,
            dpi: 192,
            primary: left == 0,
        }
    });
    (scene, span, panels)
}

#[test]
fn native_scene_reuses_pixels_across_panels_but_not_scenes_or_resizes() {
    let _com = crate::pump::Apartment::single();
    let (scene, span, mut panels) = native_scene();
    let source = Source::for_desktop(Some(scene));
    let frame = source.draw(span, &panels, None);
    assert_eq!(frame.pictures.len(), 3);
    assert!(
        frame
            .pictures
            .iter()
            .all(|(_, p)| Arc::ptr_eq(p, &frame.pictures[0].1))
    );
    assert_eq!(frame.pictures[0].1.pixels[0..3], [50, 130, 190]);
    panels[0].work.top += 38;
    assert!(unchanged(Some(scene), &frame, span, &panels));
    assert!(!unchanged(Some(Scene(b"another")), &frame, span, &panels));
    assert!(!unchanged(None, &frame, span, &panels));
    panels[2].area.right += 1;
    assert!(!unchanged(Some(scene), &frame, span, &panels));
    let updated = source.draw(span, &panels, Some(&frame));
    assert!(Arc::ptr_eq(&updated.pictures[1].1, &frame.pictures[1].1));
    assert!(!Arc::ptr_eq(&updated.pictures[2].1, &frame.pictures[2].1));
}

#[test]
fn returning_to_cached_panels_rejects_a_late_single_panel_frame() {
    let _com = crate::pump::Apartment::single();
    let (scene, span, panels) = native_scene();
    let scene = Some(scene);
    let source = Source::for_desktop(scene);
    let all = source.draw(span, &panels, None);
    let primary = &panels[1..2];
    let one = primary[0].area;
    let single = source.draw(one, primary, Some(&all));
    let before = CURRENT.replace(all);
    let (send, work) = mpsc::channel();
    let (complete, receive) = mpsc::channel();
    let loader = Loader {
        latest: Arc::default(),
        send,
        receive,
    };

    // Hold the single-display result until the original layout is back.
    loader.request(scene, one, primary);
    let (old, _, _) = work.try_recv().unwrap();
    loader.request(scene, span, &panels);
    assert!(work.try_recv().is_err());
    complete.send((old, scene, single.clone())).unwrap();
    assert_eq!(loader.apply(scene), None);
    assert!(CURRENT.with_borrow(|frame| unchanged(scene, frame, span, &panels)));

    // A later, intentional switch to that same layout must still be accepted.
    loader.request(scene, one, primary);
    let (new, _, _) = work.try_recv().unwrap();
    complete.send((new, scene, single)).unwrap();
    assert_eq!(loader.apply(scene), Some(0));
    assert!(CURRENT.with_borrow(|frame| unchanged(scene, frame, one, primary)));
    CURRENT.replace(before);
}

#[test]
fn desktop_modes_place_the_picture_in_monitor_pixels() {
    let panel = Rect::new(0, 0, 400, 200);
    assert_eq!(
        fitted(panel, 100, 100, DWPOS_FILL),
        Rect::new(0, -100, 400, 400)
    );
    assert_eq!(
        fitted(panel, 100, 100, DWPOS_FIT),
        Rect::new(100, 0, 200, 200)
    );
    assert_eq!(fitted(panel, 100, 100, DWPOS_STRETCH), panel);
    assert_eq!(
        fitted(panel, 100, 100, DWPOS_CENTER),
        Rect::new(150, 50, 100, 100)
    );
    assert_eq!(
        fitted(panel, 100, 100, DWPOS_TILE),
        Rect::new(0, 0, 100, 100)
    );
    assert_eq!(
        fitted(panel.moved(-400, 0), 100, 100, DWPOS_SPAN),
        Rect::new(-400, -100, 400, 400)
    );
}

#[test]
fn a_clipped_erase_restores_only_the_damaged_rows_and_margins() {
    let area = Rect::new(4, 2, 5, 4);
    let mut pixels = vec![0; 16 * 4];
    for y in 0..4 {
        for x in 0..5 {
            pixels[16 * y + x * 3..][..3].copy_from_slice(&[91, y as u8, x as u8]);
        }
    }
    let image = Image {
        key: Key {
            input: Input::File(PathBuf::new(), None),
            size: (10, 8),
            target: area,
            position: DWPOS_CENTER,
        },
        pixels,
        stride: 16,
        area,
    };
    let frame = Frame {
        colour: COLORREF(0xf1c311),
        slide: 0,
        pictures: vec![(area, Arc::new(image))],
    };
    render(10, 8, |dc, _| unsafe {
        assert!(frame.paint(dc));
        assert_eq!(GetPixel(dc, 6, 3), COLORREF(0x5b0102));
        let _ = PatBlt(dc, 0, 0, 10, 8, BLACKNESS);
        let saved = SaveDC(dc);
        let _ = IntersectClipRect(dc, 5, 3, 10, 7);
        assert!(frame.paint(dc));
        let _ = RestoreDC(dc, saved);
        assert_eq!(GetPixel(dc, 4, 3), COLORREF(0));
        assert_eq!(GetPixel(dc, 5, 3), COLORREF(0x5b0101));
        assert_eq!(GetPixel(dc, 8, 5), COLORREF(0x5b0304));
        assert_eq!(GetPixel(dc, 9, 3), frame.colour);
        assert_eq!(GetPixel(dc, 6, 6), frame.colour);
        let _ = PatBlt(dc, 0, 0, 10, 8, BLACKNESS);
        assert!(frame.paint_at(dc, POINT { x: 1, y: 2 }));
        assert_eq!(GetPixel(dc, 5, 1), COLORREF(0x5b0102));
        assert_eq!(GetPixel(dc, 8, 1), frame.colour);
        assert_eq!(GetPixel(dc, 7, 3), COLORREF(0x5b0304));
    });
}

#[test]
#[ignore = "Uses an invisible native list and a memory DC only"]
fn transparent_list_erases_its_parent_background() {
    use windows::Win32::System::LibraryLoader::GetProcAddress;
    use windows::Win32::UI::Controls::*;
    let colour = COLORREF(0x1765b2);
    CURRENT.replace(Frame {
        colour,
        pictures: vec![],
        slide: 0,
    });
    unsafe {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES,
        })
        .ok()
        .unwrap();
        let parent = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            160,
            120,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let list = CreateWindowExW(
            WS_EX_TRANSPARENT,
            WC_LISTVIEWW,
            None,
            WS_CHILD | WINDOW_STYLE(LVS_NOSCROLL | LVS_ICON),
            0,
            0,
            160,
            120,
            Some(parent),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(!IsWindowVisible(parent).as_bool());
        assert!(!IsWindowVisible(list).as_bool());
        for (window, kind) in [(parent, 1), (list, 2)] {
            SetWindowSubclass(window, Some(background), kind, 0)
                .ok()
                .unwrap();
        }
        let flags = LVS_EX_DOUBLEBUFFER | LVS_EX_TRANSPARENTBKGND | LVS_EX_TRANSPARENTSHADOWTEXT;
        SendMessageW(list, LVM_SETBKCOLOR, None, Some(LPARAM(-1)));
        SendMessageW(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            Some(WPARAM(flags as usize)),
            Some(LPARAM(flags as isize)),
        );
        let check = |window, message| {
            render(160, 120, |dc, _| {
                let _ = PatBlt(dc, 0, 0, 160, 120, BLACKNESS);
                let _ = IntersectClipRect(dc, 15, 20, 90, 95);
                SendMessageW(
                    window,
                    message,
                    Some(WPARAM(dc.0 as usize)),
                    Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
                );
                assert_eq!(GetPixel(dc, 15, 20), colour);
                assert_eq!(GetPixel(dc, 89, 94), colour);
            });
        };
        check(parent, WM_PRINTCLIENT);
        check(list, WM_ERASEBKGND);
        // Only the version 6 control from the application manifest forwards
        // WM_PRINTCLIENT to its parent. Cargo's unit test host uses version 5.
        let module = HMODULE(GetClassLongPtrW(list, GCLP_HMODULE) as _);
        let proc = GetProcAddress(module, windows::core::s!("DllGetVersion"));
        let version = std::mem::transmute::<FARPROC, DLLGETVERSIONPROC>(proc).unwrap();
        let mut info = DLLVERSIONINFO {
            cbSize: size_of::<DLLVERSIONINFO>() as u32,
            ..Default::default()
        };
        version(&mut info).ok().unwrap();
        println!(
            "Common controls {}.{}",
            info.dwMajorVersion, info.dwMinorVersion
        );
        if info.dwMajorVersion >= 6 {
            check(list, WM_PRINTCLIENT);
        }
        DestroyWindow(parent).unwrap();
    }
}

#[test]
#[ignore = "Measure cached wallpaper refreshes on three 4K panels with the same image"]
fn repeated_4k_scene_refresh() {
    use std::hint::black_box;
    use std::time::Instant;
    let _com = crate::pump::Apartment::single();
    let picture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../win/assets/alley.jpg");
    let scene = Scene(std::fs::read(&picture).unwrap().leak());
    let screens = [0, -3840, 3840].map(|left| {
        let area = Rect::new(left, 0, 3840, 2160);
        Monitor {
            area,
            work: area,
            name: left.to_string(),
            handle: 0,
            dpi: 192,
            primary: left == 0,
        }
    });
    let span = Rect::new(-3840, 0, 11520, 2160);
    // Give the file path a warm cache, even skipping the Windows settings query.
    let source = Source {
        scene: None,
        fallback: Some(picture.display().to_string()),
        ..Source::for_desktop(Some(scene))
    };
    let disk = source.draw(span, &screens, None);
    let native = Source::for_desktop(Some(scene)).draw(span, &screens, None);
    assert_eq!(disk.pictures.len(), 3);
    assert_eq!(native.pictures.len(), 3);
    for ((a, old), (b, new)) in disk.pictures.iter().zip(&native.pictures) {
        assert_eq!(a, b);
        assert!(old.pixels == new.pixels);
        assert!(Arc::ptr_eq(new, &native.pictures[0].1));
    }
    let expected = Some(scene);
    let prior = std::mem::replace(&mut *crate::pump::lock(&SCENE), expected);
    let before = CURRENT.replace(native);
    let (send, work) = mpsc::channel();
    let (_, receive) = mpsc::channel();
    let loader = Loader {
        latest: Arc::default(),
        send,
        receive,
    };
    let mut files = Vec::new();
    let mut hits = Vec::new();
    for _ in 0..11 {
        let start = Instant::now();
        for _ in 0..128 {
            black_box(source.draw(black_box(span), black_box(&screens), Some(&disk)));
        }
        files.push(start.elapsed().as_nanos() / 128);
        let start = Instant::now();
        for _ in 0..16384 {
            loader.load(black_box(span), black_box(&screens));
        }
        hits.push(start.elapsed().as_nanos() / 16384);
    }
    CURRENT.replace(before);
    *crate::pump::lock(&SCENE) = prior;
    assert!(work.try_recv().is_err());
    files.sort_unstable();
    hits.sort_unstable();
    println!(
        "Median per unchanged refresh (11 rounds, same pixels), cached file {} ns, native {} ns",
        files[5], hits[5]
    );
}

#[test]
#[ignore = "Write a three-monitor WIC and GDI preview under target/desktop-preview"]
fn three_4k_monitors() {
    let _com = crate::pump::Apartment::single();
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/desktop-preview");
    std::fs::create_dir_all(&directory).unwrap();
    let span = Rect::new(-3840, 0, 11520, 2160);
    let screens = [0, -3840, 3840].map(|left| {
        let area = Rect::new(left, 0, 3840, 2160);
        Monitor {
            area,
            work: area,
            name: format!("Panel {left}"),
            handle: 0,
            dpi: 192,
            primary: left == 0,
        }
    });
    let mut source = Source {
        scene: None,
        colour: COLORREF(0xe3cc80),
        position: DWPOS_FILL,
        paths: Vec::new(),
        fallback: None,
        slide: 0,
    };
    for (number, screen) in screens.iter().enumerate() {
        let path = directory.join(format!("monitor-{number}.png"));
        let mut pixels = Vec::new();
        for y in 0..108 {
            for x in 0..192 {
                let mut colour = [210, 50 + y as u8, 40 + x as u8];
                colour.rotate_left(number);
                if (x - 96i32).pow(2) + (y - 54i32).pow(2) < 22 * 22 {
                    colour = [120, 224, 245];
                }
                pixels.extend(colour);
                pixels.push(255);
            }
        }
        let picture = Picture {
            width: 192,
            height: 108,
            pixels: pixels.into(),
        };
        std::fs::write(&path, picture.to_png().unwrap()).unwrap();
        source.paths.push((screen.area, path.display().to_string()));
    }
    let now = std::time::Instant::now();
    let frame = source.draw(span, &screens, None);
    let elapsed = now.elapsed();
    assert_eq!(frame.pictures.len(), 3);
    assert_eq!(frame.pictures[1].0.left, 0);
    assert_eq!(frame.pictures[0].0.left, 3840);
    assert_eq!(frame.pictures[2].0.left, 7680);
    let size: usize = frame
        .pictures
        .iter()
        .map(|(_, image)| image.pixels.len())
        .sum();
    println!("3 panels, 3 images. {size} bytes in {elapsed:?}");
    let w = span.width();
    let h = span.height();
    render(w, h, |dc, address| unsafe {
        let bytes = || {
            let _ = GdiFlush();
            std::slice::from_raw_parts(address, (w * h * 4) as usize)
        };
        assert!(frame.paint(dc));
        let mut full = bytes().to_vec();
        for (area, image) in &frame.pictures {
            for y in 0..h as usize {
                let x = area.left as usize;
                let row = (y * w as usize + x) * 4;
                let expected = &image.pixels[y * image.stride..][..area.width() as usize * 3];
                let actual = &full[row..][..area.width() as usize * 4];
                assert!(
                    actual
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(expected.as_chunks::<3>().0)
                        .all(|(a, b)| &a[..3] == b)
                );
            }
        }
        for i in 1..20 {
            let _ = PatBlt(dc, 3810 - i, 500 + i, 4000, 100, DSTINVERT);
            let saved = SaveDC(dc);
            let _ = IntersectClipRect(dc, 3810 - i, 500 + i, 7810 - i, 600 + i);
            assert!(frame.paint(dc));
            let _ = RestoreDC(dc, saved);
        }
        assert!(full == bytes());
        let mut small = vec![];
        for row in full.chunks_exact_mut(w as usize * 4).step_by(8) {
            for pixel in row.as_chunks_mut::<4>().0.iter_mut().step_by(8) {
                pixel[3] = 255;
                small.extend_from_slice(pixel);
            }
        }
        let preview = Picture {
            width: w as u32 / 8,
            height: h as u32 / 8,
            pixels: small.into(),
        };
        std::fs::write(directory.join("three.png"), preview.to_png().unwrap()).unwrap();
        source.paths.clear();
        source.fallback = Some(String::new());
        assert!(source.draw(span, &screens, Some(&frame)).paint(dc));
        assert_eq!(GetPixel(dc, 500, 700), source.colour);
    });
    source.fallback = Some(directory.join("monitor-0.png").display().to_string());
    let same = source.draw(span, &screens, Some(&frame));
    assert!(
        same.pictures
            .iter()
            .all(|(_, picture)| Arc::ptr_eq(&frame.pictures[0].1, picture))
    );
}
