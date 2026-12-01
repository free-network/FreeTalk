//! The browser side of images (phase 7): reading picked, pasted and dropped
//! files, re-encoding through a canvas (which drops EXIF, XMP and other
//! metadata), rotate and crop, thumbnails, and object URLs for verified
//! bytes. Nothing here fetches a remote URL: every image comes from bytes
//! this client holds and has checked against its file contract's hashes.
//!
//! Natively (tests) every function is a stub.

/// How an image is edited before upload: quarter turns clockwise, and the
/// fraction cut from each edge (0..0.45).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Edits {
    pub turns: u8,
    pub crop: [f32; 4],
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(inline_js = "
let picked = null;
export function ft_set_picked_callback(cb) { picked = cb; }
function hand(files) {
    if (!picked) return false;
    let any = false;
    for (const f of files) {
        if (!f) continue;
        any = true;
        f.arrayBuffer().then(b => picked(new Uint8Array(b), f.name || 'pasted image', f.type || ''));
    }
    return any;
}
// Paste and drop on `zoneId` (once per element), and the file input `inputId`.
export function ft_wire_inputs(zoneId, inputId) {
    const zone = document.getElementById(zoneId);
    if (zone && !zone.__ftWired) {
        zone.__ftWired = true;
        zone.addEventListener('paste', e => {
            const files = [...(e.clipboardData?.items || [])]
                .filter(i => i.kind === 'file' && i.type.startsWith('image/'))
                .map(i => i.getAsFile());
            if (files.length && hand(files)) e.preventDefault();
        });
        zone.addEventListener('dragover', e => {
            if ([...(e.dataTransfer?.types || [])].includes('Files')) e.preventDefault();
        });
        zone.addEventListener('drop', e => {
            const files = [...(e.dataTransfer?.files || [])];
            if (files.length && hand(files)) e.preventDefault();
        });
    }
    const input = document.getElementById(inputId);
    if (input && !input.__ftWired) {
        input.__ftWired = true;
        input.addEventListener('change', () => { hand([...(input.files || [])]); input.value = ''; });
    }
}
export function ft_open_picker(inputId) {
    document.getElementById(inputId)?.click();
}
async function draw(bytes, type, turns, crop, maxDim) {
    const bmp = await createImageBitmap(new Blob([bytes], { type }));
    const [l, t, r, b] = crop;
    const sx = Math.round(bmp.width * l), sy = Math.round(bmp.height * t);
    const sw = Math.max(1, Math.round(bmp.width * (1 - l - r)));
    const sh = Math.max(1, Math.round(bmp.height * (1 - t - b)));
    const scale = Math.min(1, maxDim / Math.max(sw, sh));
    const w = Math.max(1, Math.round(sw * scale)), h = Math.max(1, Math.round(sh * scale));
    const q = ((turns % 4) + 4) % 4;
    const c = document.createElement('canvas');
    c.width = q % 2 ? h : w;
    c.height = q % 2 ? w : h;
    const ctx = c.getContext('2d');
    ctx.translate(c.width / 2, c.height / 2);
    ctx.rotate(q * Math.PI / 2);
    ctx.drawImage(bmp, sx, sy, sw, sh, -w / 2, -h / 2, w, h);
    bmp.close?.();
    return c;
}
function blobOf(c, type, quality) {
    return new Promise((ok, err) => c.toBlob(b => b ? ok(b) : err(new Error('encode failed')), type, quality));
}
// Re-encode `bytes` through a canvas: edits applied, the longest side at most
// `maxDim`, as `outType` (the browser may answer another type; the caller
// sniffs the bytes). Rejects if the browser cannot decode the image.
export async function ft_reencode(bytes, type, turns, l, t, r, b, maxDim, outType, quality) {
    const c = await draw(bytes, type, turns, [l, t, r, b], maxDim);
    const blob = await blobOf(c, outType, quality);
    return new Uint8Array(await blob.arrayBuffer());
}
// The decoded size, or rejects.
export async function ft_dimensions(bytes, type) {
    const bmp = await createImageBitmap(new Blob([bytes], { type }));
    const out = [bmp.width, bmp.height];
    bmp.close?.();
    return out;
}
// Draw `bytes` (edits applied) into the canvas `id`, for the upload preview.
export async function ft_preview(id, bytes, type, turns, l, t, r, b) {
    const src = await draw(bytes, type, turns, [l, t, r, b], 480);
    const c = document.getElementById(id);
    if (!c) return;
    c.width = src.width; c.height = src.height;
    c.getContext('2d').drawImage(src, 0, 0);
}
export function ft_object_url(bytes, type) {
    return URL.createObjectURL(new Blob([bytes], { type }));
}
// Draw verified bytes into canvas `id`: the fallback when the page's content
// security policy refuses blob: images.
export async function ft_draw_into(id, bytes, type) {
    const bmp = await createImageBitmap(new Blob([bytes], { type }));
    const c = document.getElementById(id);
    if (!c) return;
    c.width = bmp.width; c.height = bmp.height;
    c.getContext('2d').drawImage(bmp, 0, 0);
    bmp.close?.();
}
")]
    extern "C" {
        pub fn ft_set_picked_callback(cb: &Closure<dyn FnMut(js_sys::Uint8Array, String, String)>);
        pub fn ft_wire_inputs(zone_id: &str, input_id: &str);
        pub fn ft_open_picker(input_id: &str);
        #[wasm_bindgen(catch)]
        pub async fn ft_reencode(
            bytes: &[u8],
            ty: &str,
            turns: u8,
            l: f32,
            t: f32,
            r: f32,
            b: f32,
            max_dim: u32,
            out_type: &str,
            quality: f32,
        ) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(catch)]
        pub async fn ft_dimensions(bytes: &[u8], ty: &str) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(catch)]
        pub async fn ft_preview(
            id: &str,
            bytes: &[u8],
            ty: &str,
            turns: u8,
            l: f32,
            t: f32,
            r: f32,
            b: f32,
        ) -> Result<JsValue, JsValue>;
        pub fn ft_object_url(bytes: &[u8], ty: &str) -> String;
        #[wasm_bindgen(catch)]
        pub async fn ft_draw_into(id: &str, bytes: &[u8], ty: &str) -> Result<JsValue, JsValue>;
    }
}

/// Calls `on_pick(bytes, name, type)` for every image picked, pasted or
/// dropped from now on (one callback per page; the latest wins).
pub fn set_picked_callback(on_pick: impl FnMut(Vec<u8>, String, String) + 'static) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::prelude::Closure;
        let mut on_pick = on_pick;
        let cb = Closure::<dyn FnMut(js_sys::Uint8Array, String, String)>::new(
            move |b: js_sys::Uint8Array, name: String, ty: String| on_pick(b.to_vec(), name, ty),
        );
        imp::ft_set_picked_callback(&cb);
        cb.forget();
    }
    #[cfg(not(target_arch = "wasm32"))]
    drop(on_pick);
}

/// Paste and drop on element `zone_id`, picks from file input `input_id`.
pub fn wire_inputs(zone_id: &str, input_id: &str) {
    #[cfg(target_arch = "wasm32")]
    imp::ft_wire_inputs(zone_id, input_id);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (zone_id, input_id);
}

pub fn open_picker(input_id: &str) {
    #[cfg(target_arch = "wasm32")]
    imp::ft_open_picker(input_id);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = input_id;
}

/// Re-encodes through a canvas. `Err` when the browser cannot decode it.
#[allow(clippy::too_many_arguments)]
pub async fn reencode(
    bytes: &[u8],
    ty: &str,
    edits: Edits,
    max_dim: u32,
    out_type: &str,
    quality: f32,
) -> Result<Vec<u8>, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let [l, t, r, b] = edits.crop;
        imp::ft_reencode(
            bytes,
            ty,
            edits.turns,
            l,
            t,
            r,
            b,
            max_dim,
            out_type,
            quality,
        )
        .await
        .map(|v| js_sys::Uint8Array::new(&v).to_vec())
        .map_err(|e| format!("{e:?}"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (ty, edits, max_dim, out_type, quality);
        Ok(bytes.to_vec())
    }
}

pub async fn preview(id: &str, bytes: &[u8], ty: &str, edits: Edits) {
    #[cfg(target_arch = "wasm32")]
    {
        let [l, t, r, b] = edits.crop;
        let _ = imp::ft_preview(id, bytes, ty, edits.turns, l, t, r, b).await;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (id, bytes, ty, edits);
}

/// Whether the browser decodes `bytes` (as `ty`).
pub async fn decodes(bytes: &[u8], ty: &str) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        imp::ft_dimensions(bytes, ty).await.is_ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (bytes, ty);
        true
    }
}

/// An object URL for verified bytes (empty natively).
pub fn object_url(bytes: &[u8], ty: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        imp::ft_object_url(bytes, ty)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (bytes, ty);
        String::new()
    }
}

pub async fn draw_into(id: &str, bytes: &[u8], ty: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = imp::ft_draw_into(id, bytes, ty).await;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (id, bytes, ty);
}
