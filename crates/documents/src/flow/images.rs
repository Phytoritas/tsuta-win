fn upload(rt: &ID2D1RenderTarget, pic: &Picture) -> WinResult<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.,
        dpiY: 96.,
    };
    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: pic.width,
                height: pic.height,
            },
            Some(pic.pixels.as_ptr().cast()),
            pic.width * 4,
            &props,
        )
    }
}
#[cfg(feature = "formats")]
fn decode(data: &[u8], width: u32, height: u32) -> Option<Picture> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
    }
    let _apt = Apartment;
    let renderer = Renderer::new().ok()?;

    unsafe {
        let frame = renderer.frame(data).ok()?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 30_000_000 {
            return None;
        }
        let scaler = renderer.wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, width, height, WICBitmapInterpolationModeFant)
            .ok()?;
        let src = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &scaler).ok()?;
        let mut pixels = vec![0; (width * height * 4) as usize];
        src.CopyPixels(null(), width * 4, &mut pixels).ok()?;
        Some(Picture {
            width,
            height,
            pixels,
        })
    }
}

// A group of large pictures can dominate a slide. Only compressed bytes and
// decoded pixels cross threads. COM objects stay in their creating apartment.
#[cfg(feature = "formats")]
fn predecode(page: &Page, scale: f32) -> std::collections::HashMap<usize, Picture> {
    let mut jobs = Vec::new();
    let mut budget = 24usize << 20;
    let mut pixels = 8_000_000;
    let mut images = std::collections::HashMap::new();
    for (i, mark) in page.marks.iter().enumerate() {
        let Mark::Image(r, src @ Source::Part(_, key), [l, t, right, bottom]) = mark else {
            continue;
        };
        if !matches!(
            key.rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "jpg" | "jpeg"
        ) {
            continue;
        }
        let w = (r.w * scale / (1. - l - right).clamp(0.01, 100.)).clamp(1., 8192.) as u32;
        let h = (r.h * scale / (1. - t - bottom).clamp(0.01, 100.)).clamp(1., 8192.) as u32;
        if w * h < 25_000 || w * h > pixels {
            continue;
        }
        jobs.push((i, src, w, h));
        pixels -= w * h;
        if jobs.len() == 12 {
            break;
        }
    }
    if jobs.len() < 2 {
        return images;
    }
    for group in jobs.chunks(4) {
        std::thread::scope(|scope| {
            let mut threads = Vec::new();
            for &(i, src, w, h) in group {
                let Source::Part(pkg, key) = src else {
                    continue;
                };
                let Ok(bytes) = pkg.read(key, budget) else {
                    continue;
                };
                budget -= bytes.len();
                if let Ok(task) = std::thread::Builder::new()
                    .name("trellis-picture".into())
                    .spawn_scoped(scope, move || decode(&bytes, w, h))
                {
                    threads.push((i, task))
                }
            }
            for (i, task) in threads {
                if let Ok(Some(pic)) = task.join() {
                    images.insert(i, pic);
                }
            }
        })
    }
    images
}
