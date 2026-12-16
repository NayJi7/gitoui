use std::{
    fs,
    io::Cursor,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use image::{imageops::FilterType, GenericImageView, ImageFormat, Rgba, RgbaImage};
use md5::{Digest, Md5};
use ratatui::style::Color;
#[cfg(test)]
use ratatui::style::Style;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    event::{AppEvent, Sender},
    protocol::{ImageProtocol, PreparedImage, PreparedImageCell},
};

/// Max concurrent HTTP avatar fetches.  Keeps the thread count bounded and
/// avoids saturating the connection pool or triggering GitHub rate limits.
const MAX_CONCURRENT_FETCHES: usize = 4;

/// State shared between the main thread and fetch threads.  A single Mutex
/// instead of two avoids double-locking on every `prefetch()` call.
struct FetchState {
    in_flight: FxHashSet<String>,
    missing: FxHashSet<String>,
}

pub struct AvatarManager {
    cache_dir: PathBuf,
    image_protocol: ImageProtocol,
    next_image_id: u32,
    prepared_image_map: FxHashMap<String, PreparedImage>,
    image_ids: FxHashSet<u32>,
    pending_uploads: Vec<String>,
    github_repos: Vec<String>,
    github_token: Option<String>,
    github_avatars: bool,
    /// The image ids of the avatars placed on screen, one per screen cell
    /// (see `cells_at`), with that cell, so a clean-up evicts them all.
    placed_ids: Arc<Mutex<FxHashMap<u32, (u16, u16)>>>,
    fetch_state: Arc<Mutex<FetchState>>,
    active_fetches: Arc<AtomicUsize>,
    http_client: Arc<reqwest::blocking::Client>,
    event_sender: Option<Sender>,
}

impl Clone for AvatarManager {
    fn clone(&self) -> Self {
        Self {
            cache_dir: self.cache_dir.clone(),
            image_protocol: self.image_protocol,
            next_image_id: self.next_image_id,
            prepared_image_map: self.prepared_image_map.clone(),
            image_ids: self.image_ids.clone(),
            pending_uploads: Vec::new(),
            github_repos: self.github_repos.clone(),
            github_token: self.github_token.clone(),
            github_avatars: self.github_avatars,
            placed_ids: self.placed_ids.clone(),
            fetch_state: self.fetch_state.clone(),
            active_fetches: self.active_fetches.clone(),
            http_client: self.http_client.clone(),
            event_sender: self.event_sender.clone(),
        }
    }
}

impl AvatarManager {
    pub fn new(
        _image_protocol: ImageProtocol,
        github_repos: Vec<String>,
        github_token: Option<String>,
        event_sender: Option<Sender>,
    ) -> Self {
        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("gitoui")
            .join("avatars-v5");
        let _ = fs::create_dir_all(&cache_dir);

        let http_client = Arc::new(
            reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::limited(3))
                .build()
                .unwrap_or_default(),
        );

        Self {
            cache_dir,
            image_protocol: _image_protocol,
            next_image_id: 1,
            prepared_image_map: FxHashMap::default(),
            image_ids: FxHashSet::default(),
            pending_uploads: Vec::new(),
            github_repos,
            github_token,
            github_avatars: true,
            placed_ids: Arc::new(Mutex::new(FxHashMap::default())),
            fetch_state: Arc::new(Mutex::new(FetchState {
                in_flight: FxHashSet::default(),
                missing: FxHashSet::default(),
            })),
            active_fetches: Arc::new(AtomicUsize::new(0)),
            http_client,
            event_sender,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.github_avatars
            && self
                .github_token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty())
    }

    pub fn set_github_avatars(&mut self, enabled: bool) {
        self.github_avatars = enabled;
        if !enabled {
            self.prepared_image_map.clear();
            self.pending_uploads.clear();
            self.image_ids.clear();
            self.placed_ids.lock().unwrap().clear();
        }
    }

    pub fn set_github_token(&mut self, github_token: Option<String>) {
        self.github_token = github_token;
        let mut state = self.fetch_state.lock().unwrap();
        state.in_flight.clear();
        state.missing.clear();
        drop(state);
        if !self.is_enabled() {
            self.prepared_image_map.clear();
            self.pending_uploads.clear();
        }
    }

    fn email_to_path(&self, email: &str) -> PathBuf {
        let hash = hex_lower(&Md5::digest(email.trim().to_lowercase()));
        self.cache_dir.join(format!("{hash}.png"))
    }

    fn image_key(email: &str, height_cells: u16, selected: bool) -> String {
        format!(
            "{}:{}:{}",
            height_cells,
            if selected { "s" } else { "n" },
            email.trim().to_lowercase()
        )
    }

    pub fn ensure_uploaded(
        &mut self,
        email: &str,
        height_cells: u16,
        selected: bool,
        bg: Color,
    ) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let key = Self::image_key(email, height_cells, selected);
        if self.prepared_image_map.contains_key(&key) {
            return false;
        }
        let path = self.email_to_path(email);
        let Ok(bytes) = fs::read(&path) else {
            return false;
        };
        if bytes.is_empty() {
            return false;
        }
        let png_data = if selected {
            let Some(source) = image::load_from_memory(&bytes).ok() else {
                let _ = fs::remove_file(path);
                return false;
            };
            let Some(avatar) = rounded_avatar_on_background(&source, ratatui_color_to_rgba(bg))
            else {
                return false;
            };
            let mut out = Cursor::new(Vec::new());
            if avatar.write_to(&mut out, ImageFormat::Png).is_err() {
                return false;
            }
            out.into_inner()
        } else {
            let Ok(source) = image::load_from_memory(&bytes) else {
                let _ = fs::remove_file(path);
                return false;
            };
            let Some(avatar) = rounded_avatar_on_background(&source, ratatui_color_to_rgba(bg))
            else {
                return false;
            };
            let mut out = Cursor::new(Vec::new());
            if avatar.write_to(&mut out, ImageFormat::Png).is_err() {
                return false;
            }
            out.into_inner()
        };
        let cell_width = height_cells as usize * 2;
        let image_id = self.next_image_id;
        self.next_image_id = self.next_image_id.wrapping_add(1);
        let mut prepared = self
            .image_protocol
            .prepare_image(&png_data, cell_width, image_id);
        if let Some(upload_data) = prepared.take_upload_data() {
            self.pending_uploads.push(upload_data);
        }
        self.image_ids.insert(image_id);
        self.prepared_image_map.insert(key, prepared);
        true
    }

    pub fn prepared_image(
        &self,
        email: &str,
        height_cells: u16,
        selected: bool,
    ) -> Option<&PreparedImage> {
        self.prepared_image_map
            .get(&Self::image_key(email, height_cells, selected))
    }

    pub fn cached_avatar_exists(&self, email: &str) -> bool {
        self.email_to_path(email)
            .metadata()
            .is_ok_and(|metadata| metadata.len() > 0)
    }

    /// Reset the upload-tracking state so the next render re-emits the
    /// image-protocol bytes for whatever cells happen to be on screen.
    ///
    /// Notably DOES NOT drop `prepared_image_map`: the PreparedImage
    /// values (decoded PNG + image-protocol payload) survive across
    /// view transitions. Dropping them would force a disk read +
    /// image decode + PNG re-encode for every visible avatar on the
    /// next frame, which is what we used to do and the user
    /// reported as a "long freeze" after closing a commit detail or
    /// escaping the config view. The image-protocol bytes are still
    /// in the cells from the previous render; ratatui's diff will
    /// re-emit them naturally if cells changed, and the in-memory
    /// cache means `ensure_uploaded` short-circuits on the cache-hit
    /// path instead of paying the encode cost again.
    pub fn clear_prepared_images(&mut self) {
        self.pending_uploads.clear();
        self.image_ids.clear();
        self.placed_ids.lock().unwrap().clear();
        // Allow previously-failed lookups to be retried on the next upload cycle.
        self.fetch_state.lock().unwrap().missing.clear();
    }

    pub fn drain_pending_uploads(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_uploads)
    }

    pub fn image_ids_sorted(&self) -> Vec<u32> {
        let mut ids = self.image_ids.iter().copied().collect::<Vec<u32>>();
        ids.extend(self.placed_ids.lock().unwrap().keys().copied());
        ids.sort();
        ids.dedup();
        ids
    }

    /// Removes the avatars placed at the screen cells `cells` (see
    /// `cells_at`): a view that no longer draws one there says so, or its
    /// placement would stay on top of whatever the cell shows now.
    pub fn evict_at(&self, cells: &[(u16, u16)]) {
        if cells.is_empty() {
            return;
        }
        let mut placed = self.placed_ids.lock().unwrap();
        let ids: Vec<u32> = placed
            .iter()
            .filter(|(_, pos)| cells.contains(pos))
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            placed.remove(id);
        }
        drop(placed);
        let _ = self.image_protocol.delete_images(&ids);
    }

    /// The cells of `prepared` to write at screen cell (`x`, `y`).
    ///
    /// With Kitty, each cell sends the whole image (`a=T`) under its image
    /// id, and sending an image again under an id deletes every placement
    /// of that id: the same avatar on several rows (one author, many
    /// commits) only stayed on the last row drawn. So each screen cell gets
    /// an id of its own, derived from the image's and the position. The
    /// other protocols place the image where its bytes are written, and get
    /// the cells as they are.
    pub fn cells_at(&self, prepared: &PreparedImage, x: u16, y: u16) -> Vec<PreparedImageCell> {
        let mut cells = prepared.cells().to_vec();
        let Some(base) = prepared.image_id() else {
            return cells;
        };
        let id = placed_image_id(base, x, y);
        let (from, to) = (format!(",i={base},"), format!(",i={id},"));
        let Some(first) = cells.first_mut() else {
            return cells;
        };
        if !first.symbol().contains(&from) {
            return cells;
        }
        *first = PreparedImageCell::new(
            first.symbol().replacen(&from, &to, 1),
            first.style(),
            first.skip(),
        );
        self.placed_ids.lock().unwrap().insert(id, (x, y));
        cells
    }

    // ─── Login-keyed API ────────────────────────────────────────
    //
    // The email/commit-hash path roundtrips through GitHub's commit
    // endpoint to resolve an avatar URL. For PRs and Issues we
    // already know the GitHub login, so we can short-circuit to
    // `https://github.com/{login}.png`, a single redirect to the
    // canonical avatar CDN, no auth needed, no rate limit relevant.
    //
    // All three helpers (`prefetch_login`, `ensure_uploaded_login`,
    // `prepared_image_login`, `cached_avatar_exists_login`) share the
    // existing on-disk cache + in-flight bookkeeping by namespacing
    // the lookup key under `@login/`. That keeps email-keyed entries
    // and login-keyed entries strictly disjoint (so a coincidental
    // hash collision is impossible) while reusing every bit of the
    // existing prepared-image / upload machinery.

    /// Cache key under which a login lives, guaranteed disjoint
    /// from any real email since `@login/` cannot appear in a
    /// well-formed email local-part.
    fn login_storage_key(login: &str) -> String {
        format!("@login/{}", login.trim().to_lowercase())
    }

    pub fn ensure_uploaded_login(
        &mut self,
        login: &str,
        height_cells: u16,
        selected: bool,
        bg: Color,
    ) -> bool {
        let key = Self::login_storage_key(login);
        self.ensure_uploaded(&key, height_cells, selected, bg)
    }

    pub fn prepared_image_login(
        &self,
        login: &str,
        height_cells: u16,
        selected: bool,
    ) -> Option<&PreparedImage> {
        let key = Self::login_storage_key(login);
        self.prepared_image(&key, height_cells, selected)
    }

    pub fn cached_avatar_exists_login(&self, login: &str) -> bool {
        let key = Self::login_storage_key(login);
        self.cached_avatar_exists(&key)
    }

    /// Fire a background fetch of the user's GitHub avatar. No-op
    /// when avatars are disabled, the login is empty, the avatar is
    /// already on disk, or another fetch for this login is in
    /// flight. Bounded by the same `MAX_CONCURRENT_FETCHES` budget
    /// as the email-keyed path.
    pub fn prefetch_login(&self, login: &str) {
        if !self.is_enabled() {
            return;
        }
        let trimmed = login.trim();
        if trimmed.is_empty() {
            return;
        }
        let storage_key = Self::login_storage_key(login);
        let in_flight_key = storage_key.clone();

        {
            let mut state = self.fetch_state.lock().unwrap();
            if state.missing.contains(&in_flight_key) {
                return;
            }
            if self.active_fetches.load(Ordering::Relaxed) >= MAX_CONCURRENT_FETCHES {
                return;
            }
            if !state.in_flight.insert(in_flight_key.clone()) {
                return;
            }
        }

        let path = self.email_to_path(&storage_key);
        if let Ok(metadata) = path.metadata() {
            if metadata.len() > 0 {
                self.fetch_state
                    .lock()
                    .unwrap()
                    .in_flight
                    .remove(&in_flight_key);
                return;
            }
            let _ = fs::remove_file(&path);
        }

        self.active_fetches.fetch_add(1, Ordering::Relaxed);

        let path_clone = path.clone();
        let fetch_state = self.fetch_state.clone();
        let active_fetches = self.active_fetches.clone();
        let event_sender = self.event_sender.clone();
        let client = self.http_client.clone();
        // The URL the API gave with the login, else `github.com/{login}.png`
        // (a redirect to the canonical CDN). A small size keeps the fetch
        // bounded.
        let url = login_avatar_url(trimmed);
        crate::panic_guard::spawn_protected("avatar-fetch-login", move || {
            let mut found_avatar = false;
            if let Ok(resp) = client.get(&url).header("User-Agent", "gitoui").send() {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes() {
                        if bytes.len() > 100 && image::load_from_memory(&bytes).is_ok() {
                            write_avatar_atomic(&path_clone, bytes.to_vec());
                            found_avatar = true;
                        }
                    }
                }
            }
            active_fetches.fetch_sub(1, Ordering::Relaxed);
            finish_avatar_fetch(&fetch_state, &in_flight_key, found_avatar);
            if found_avatar {
                if let Some(sender) = event_sender {
                    sender.try_send(AppEvent::AvatarsUpdated);
                }
            }
        });
    }

    pub fn prefetch(&self, commit_hashes: Vec<String>, email: &str) {
        let Some(token) = self.github_token.clone() else {
            return;
        };
        if self.github_repos.is_empty() {
            return;
        }
        let email_key = email.trim().to_lowercase();

        // Single lock for all state checks, avoids double-locking
        {
            let mut state = self.fetch_state.lock().unwrap();
            if state.missing.contains(&email_key) {
                return;
            }
            // Don't add to in_flight if we're already at the concurrency limit
            // the next prefetch call on the following frame will retry.
            if self.active_fetches.load(Ordering::Relaxed) >= MAX_CONCURRENT_FETCHES {
                return;
            }
            if !state.in_flight.insert(email_key.clone()) {
                return; // already fetching
            }
        }

        let path = self.email_to_path(email);
        if let Ok(metadata) = path.metadata() {
            if metadata.len() > 0 {
                // Already on disk, remove from in_flight without fetch
                self.fetch_state
                    .lock()
                    .unwrap()
                    .in_flight
                    .remove(&email_key);
                return;
            }
            let _ = fs::remove_file(&path);
        }

        self.active_fetches.fetch_add(1, Ordering::Relaxed);

        let path_clone = path.clone();
        let repos = self.github_repos.clone();
        let fetch_state = self.fetch_state.clone();
        let active_fetches = self.active_fetches.clone();
        let event_sender = self.event_sender.clone();
        let client = self.http_client.clone();

        crate::panic_guard::spawn_protected("avatar-fetch-commit", move || {
            let mut found_avatar = false;

            let url = resolve_github_commit_avatar_url(&client, &repos, &commit_hashes, &token);

            if let Some(url) = url {
                match client.get(&url).send() {
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(bytes) = resp.bytes() {
                            if bytes.len() > 100 && image::load_from_memory(&bytes).is_ok() {
                                write_avatar_atomic(&path_clone, bytes.to_vec());
                                found_avatar = true;
                            }
                        }
                    }
                    _ => {}
                }
            }

            active_fetches.fetch_sub(1, Ordering::Relaxed);
            finish_avatar_fetch(&fetch_state, &email_key, found_avatar);

            if found_avatar {
                if let Some(sender) = event_sender {
                    sender.try_send(AppEvent::AvatarsUpdated);
                }
            }
        });
    }
}

/// The avatar URL GitHub gave with each login seen in its API responses,
/// lowercase login first. `github.com/{login}.png` does not serve every
/// account: bots (`dependabot[bot]`, `Copilot`) get a 404 there.
fn known_avatar_urls() -> &'static Mutex<FxHashMap<String, String>> {
    static URLS: std::sync::OnceLock<Mutex<FxHashMap<String, String>>> = std::sync::OnceLock::new();
    URLS.get_or_init(Default::default)
}

/// Keeps the avatar URL the GitHub API gave for `login`.
pub fn remember_avatar_url(login: &str, url: &str) {
    let (login, url) = (login.trim(), url.trim());
    if login.is_empty() || !url.starts_with("https://") {
        return;
    }
    known_avatar_urls()
        .lock()
        .unwrap()
        .insert(login.to_lowercase(), url.to_string());
}

/// Where to download the avatar of `login`: the URL the API gave for it,
/// or else `github.com/{login}.png`. Both asked for a small image.
fn login_avatar_url(login: &str) -> String {
    let known = known_avatar_urls()
        .lock()
        .unwrap()
        .get(&login.trim().to_lowercase())
        .cloned();
    match known {
        Some(url) if url.contains('?') => format!("{url}&s=128"),
        Some(url) => format!("{url}?s=128"),
        None => format!(
            "https://github.com/{}.png?size=128",
            login.trim().replace(' ', "")
        ),
    }
}

/// The image id of an avatar placed at screen cell (`x`, `y`): never 0, the
/// id Kitty reserves for images without one.
fn placed_image_id(base: u32, x: u16, y: u16) -> u32 {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    (base, x, y).hash(&mut hasher);
    (hasher.finish() as u32).max(1)
}

fn finish_avatar_fetch(fetch_state: &Arc<Mutex<FetchState>>, email_key: &str, found_avatar: bool) {
    let mut state = fetch_state.lock().unwrap();
    state.in_flight.remove(email_key);
    if !found_avatar {
        state.missing.insert(email_key.to_string());
    }
}

fn resolve_github_commit_avatar_url(
    client: &reqwest::blocking::Client,
    repos: &[String],
    commit_hashes: &[String],
    token: &str,
) -> Option<String> {
    for repo in repos {
        for commit_hash in commit_hashes.iter().take(8) {
            let url = format!("https://api.github.com/repos/{repo}/commits/{commit_hash}");
            let Ok(response) = client
                .get(&url)
                .header("Accept", "application/vnd.github+json")
                .header("User-Agent", "gitoui")
                .bearer_auth(token)
                .send()
            else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            let Ok(body) = response.text() else {
                continue;
            };
            if let Some(avatar_url) = extract_avatar_url(&body) {
                return Some(avatar_url);
            }
        }
    }
    None
}

fn extract_avatar_url(body: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    json.get("author")
        .and_then(|a| a.get("avatar_url"))
        .and_then(|u| u.as_str())
        .map(|s| s.to_string())
}

fn write_avatar_atomic(path: &PathBuf, bytes: Vec<u8>) {
    if bytes.is_empty() {
        return;
    }
    let temp_path = path.with_extension("png.tmp");
    if fs::write(&temp_path, bytes).is_ok() {
        let _ = fs::rename(&temp_path, path);
    }
}

/// Format a byte slice as lowercase hex. Replaces `format!("{:x}", digest)`
/// which broke in md-5 0.11 / digest 0.11 (the `LowerHex` impl was removed
/// from the digest output type).
fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[allow(dead_code)]
fn fallback_avatar_png(seed: &str) -> Vec<u8> {
    let digest = Md5::digest(seed.trim().to_lowercase());
    let bg = [
        80u8.saturating_add(digest[0] % 120),
        80u8.saturating_add(digest[1] % 120),
        80u8.saturating_add(digest[2] % 120),
        255,
    ];
    let fg = [
        220u8.saturating_sub(digest[3] % 80),
        220u8.saturating_sub(digest[4] % 80),
        220u8.saturating_sub(digest[5] % 80),
        255,
    ];
    let mut avatar = image::RgbaImage::new(128, 128);
    let radius_sq = 64.0f32 * 64.0f32; // squared, no sqrt needed
    let center = 63.5f32;
    for (x, y, pixel) in avatar.enumerate_pixels_mut() {
        let dx = x as f32 - center;
        let dy = y as f32 - center;
        if dx * dx + dy * dy > radius_sq {
            *pixel = Rgba([0, 0, 0, 0]);
        } else if (x / 16 + y / 16 + digest[((x / 16) % 16) as usize] as u32).is_multiple_of(3) {
            *pixel = Rgba(fg);
        } else {
            *pixel = Rgba(bg);
        }
    }
    let mut out = Cursor::new(Vec::new());
    avatar.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn ratatui_color_to_rgba(color: Color) -> [u8; 4] {
    match color {
        Color::Rgb(r, g, b) => [r, g, b, 255],
        Color::Black => [0, 0, 0, 255],
        Color::Red => [255, 0, 0, 255],
        Color::Green => [0, 255, 0, 255],
        Color::Yellow => [255, 255, 0, 255],
        Color::Blue => [0, 0, 255, 255],
        Color::Magenta => [255, 0, 255, 255],
        Color::Cyan => [0, 255, 255, 255],
        Color::Gray => [128, 128, 128, 255],
        Color::DarkGray => [64, 64, 64, 255],
        Color::LightRed => [255, 128, 128, 255],
        Color::LightGreen => [128, 255, 128, 255],
        Color::LightYellow => [255, 255, 128, 255],
        Color::LightBlue => [128, 128, 255, 255],
        Color::LightMagenta => [255, 128, 255, 255],
        Color::LightCyan => [128, 255, 255, 255],
        Color::White => [255, 255, 255, 255],
        Color::Indexed(index) => indexed_color_to_rgba(index),
        Color::Reset => [0x1a, 0x1b, 0x26, 255],
    }
}

fn indexed_color_to_rgba(index: u8) -> [u8; 4] {
    const BASIC: [[u8; 3]; 16] = [
        [0, 0, 0],
        [128, 0, 0],
        [0, 128, 0],
        [128, 128, 0],
        [0, 0, 128],
        [128, 0, 128],
        [0, 128, 128],
        [192, 192, 192],
        [128, 128, 128],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        [0, 0, 255],
        [255, 0, 255],
        [0, 255, 255],
        [255, 255, 255],
    ];

    if index < 16 {
        let [r, g, b] = BASIC[index as usize];
        return [r, g, b, 255];
    }

    if index < 232 {
        let i = index - 16;
        let channel = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
        return [channel(i / 36), channel((i % 36) / 6), channel(i % 6), 255];
    }

    let gray = 8 + (index - 232) * 10;
    [gray, gray, gray, 255]
}

#[allow(dead_code)]
fn rounded_avatar_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(bytes).ok()?;
    let (width, height) = image.dimensions();
    let side = width.min(height);
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    let mut avatar = image
        .crop_imm(x, y, side, side)
        .resize_exact(128, 128, FilterType::Triangle) // bilinear, much faster than Lanczos3
        .to_rgba8();
    let radius_sq = 64.0f32 * 64.0f32; // compare squared to avoid sqrt
    let center = 63.5f32;
    for (x, y, pixel) in avatar.enumerate_pixels_mut() {
        let dx = x as f32 - center;
        let dy = y as f32 - center;
        if dx * dx + dy * dy > radius_sq {
            *pixel = Rgba([pixel[0], pixel[1], pixel[2], 0]);
        }
    }
    let mut out = Cursor::new(Vec::new());
    avatar.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
fn rounded_avatar_on_background_png(bytes: &[u8], bg: [u8; 4]) -> Option<Vec<u8>> {
    let source = image::load_from_memory(bytes).ok()?;
    let avatar = rounded_avatar_on_background(&source, bg)?;
    let mut out = Cursor::new(Vec::new());
    avatar.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn rounded_avatar_on_background(source: &image::DynamicImage, bg: [u8; 4]) -> Option<RgbaImage> {
    let (width, height) = source.dimensions();
    let side = width.min(height);
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    let mut image = source
        .crop_imm(x, y, side, side)
        .resize_exact(128, 128, FilterType::Triangle) // bilinear, much faster than Lanczos3
        .to_rgba8();
    let radius_sq = 64.0f32 * 64.0f32; // compare squared to avoid sqrt
    let center = 63.5f32;
    // Single pass: composite alpha onto bg AND apply circular mask
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let dx = x as f32 - center;
        let dy = y as f32 - center;
        if dx * dx + dy * dy > radius_sq {
            *pixel = Rgba(bg);
        } else {
            let alpha = pixel[3] as u16;
            let inv_alpha = 255 - alpha;
            pixel[0] = ((pixel[0] as u16 * alpha + bg[0] as u16 * inv_alpha) / 255) as u8;
            pixel[1] = ((pixel[1] as u16 * alpha + bg[1] as u16 * inv_alpha) / 255) as u8;
            pixel[2] = ((pixel[2] as u16 * alpha + bg[2] as u16 * inv_alpha) / 255) as u8;
            pixel[3] = 255;
        }
    }
    Some(image)
}

#[cfg(test)]
fn prepare_avatar_cells(bytes: &[u8], cell_width: usize) -> Option<PreparedImage> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    prepare_avatar_cells_from_image(&image, cell_width)
}

#[cfg(test)]
fn prepare_avatar_cells_from_image(image: &RgbaImage, cell_width: usize) -> Option<PreparedImage> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 || cell_width == 0 {
        return None;
    }

    let mut cells = Vec::with_capacity(cell_width);
    for column in 0..cell_width {
        let x_start = (column as u32 * width) / cell_width as u32;
        let x_end = ((column as u32 + 1) * width / cell_width as u32).max(x_start + 1);
        let y_mid = height / 2;
        let top = average_region(image, x_start, x_end, 0, y_mid.max(1));
        let bottom = average_region(image, x_start, x_end, y_mid, height);
        cells.push(PreparedImageCell::new(
            "▀".to_string(),
            Style::default()
                .fg(Color::Rgb(top[0], top[1], top[2]))
                .bg(Color::Rgb(bottom[0], bottom[1], bottom[2])),
            false,
        ));
    }

    Some(PreparedImage::from_cells(cells))
}

#[cfg(test)]
fn average_region(
    image: &image::RgbaImage,
    x_start: u32,
    x_end: u32,
    y_start: u32,
    y_end: u32,
) -> [u8; 3] {
    let mut total = [0u64; 3];
    let mut count = 0u64;
    for y in y_start..y_end.max(y_start + 1).min(image.height()) {
        for x in x_start..x_end.max(x_start + 1).min(image.width()) {
            let pixel = image.get_pixel(x, y);
            total[0] += pixel[0] as u64;
            total[1] += pixel[1] as u64;
            total[2] += pixel[2] as u64;
            count += 1;
        }
    }
    if count == 0 {
        return [0, 0, 0];
    }
    [
        (total[0] / count) as u8,
        (total[1] / count) as u8,
        (total[2] / count) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_avatar_png_masks_corners_and_keeps_center() {
        let mut source = image::RgbaImage::new(32, 32);
        for pixel in source.pixels_mut() {
            *pixel = Rgba([255, 0, 0, 255]);
        }
        let mut input = Cursor::new(Vec::new());
        source.write_to(&mut input, ImageFormat::Png).unwrap();

        let output = rounded_avatar_png(input.get_ref()).unwrap();
        let rounded = image::load_from_memory(&output).unwrap().to_rgba8();

        assert_eq!(rounded.get_pixel(0, 0)[3], 0);
        assert_eq!(rounded.get_pixel(127, 0)[3], 0);
        assert_eq!(rounded.get_pixel(64, 64)[3], 255);
    }

    #[test]
    fn rounded_avatar_on_background_replaces_corners_with_background() {
        let mut source = image::RgbaImage::new(32, 32);
        for pixel in source.pixels_mut() {
            *pixel = Rgba([255, 0, 0, 255]);
        }
        let mut input = Cursor::new(Vec::new());
        source.write_to(&mut input, ImageFormat::Png).unwrap();

        let output = rounded_avatar_on_background_png(input.get_ref(), [10, 20, 30, 255]).unwrap();
        let composited = image::load_from_memory(&output).unwrap().to_rgba8();

        assert_eq!(composited.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(composited.get_pixel(64, 64).0, [255, 0, 0, 255]);
    }

    #[test]
    fn prepared_avatar_cells_use_terminal_colors_without_image_payloads() {
        let mut source = image::RgbaImage::new(32, 32);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = if y < 16 {
                Rgba([200, 10, 20, 255])
            } else if x < 16 {
                Rgba([30, 180, 40, 255])
            } else {
                Rgba([40, 50, 190, 255])
            };
        }
        let mut input = Cursor::new(Vec::new());
        source.write_to(&mut input, ImageFormat::Png).unwrap();

        let rounded = rounded_avatar_on_background_png(input.get_ref(), [10, 20, 30, 255]).unwrap();
        let mut prepared = prepare_avatar_cells(&rounded, 2).unwrap();

        assert_eq!(prepared.cells().len(), 2);
        assert!(prepared.cells().iter().all(|cell| !cell.skip()));
        assert!(prepared.cells().iter().all(|cell| cell.symbol() == "▀"));
        assert_eq!(prepared.take_upload_data(), None);
    }

    #[test]
    fn fallback_avatar_png_is_round_and_deterministic() {
        let first = fallback_avatar_png("someone@example.org");
        let second = fallback_avatar_png("someone@example.org");
        let other = fallback_avatar_png("other@example.org");

        assert_eq!(first, second);
        assert_ne!(first, other);

        let avatar = image::load_from_memory(&first).unwrap().to_rgba8();
        assert_eq!(avatar.get_pixel(0, 0)[3], 0);
        assert_eq!(avatar.get_pixel(64, 64)[3], 255);
    }

    #[test]
    fn avatars_are_disabled_without_github_auth() {
        let manager = AvatarManager::new(ImageProtocol::Iterm2, Vec::new(), None, None);

        assert!(!manager.is_enabled());
    }

    #[test]
    fn avatars_are_enabled_with_github_auth() {
        let manager = AvatarManager::new(
            ImageProtocol::Iterm2,
            Vec::new(),
            Some("token".into()),
            None,
        );

        assert!(manager.is_enabled());
    }

    #[test]
    fn each_screen_cell_places_the_avatar_under_an_id_of_its_own() {
        let png = fallback_avatar_png("someone@example.com");
        let manager = AvatarManager::new(ImageProtocol::Kitty, Vec::new(), None, None);
        let prepared = ImageProtocol::Kitty.prepare_image(&png, 2, 7);
        let first = manager.cells_at(&prepared, 3, 10);
        let second = manager.cells_at(&prepared, 3, 11);
        // Not the shared id: sending it again would delete the other rows.
        assert!(!first[0].symbol().contains(",i=7,"));
        assert_ne!(first[0].symbol(), second[0].symbol());
        assert_eq!(
            first[0].symbol(),
            manager.cells_at(&prepared, 3, 10)[0].symbol()
        );
        // A clean-up deletes them, and a cell no longer drawn on loses its own.
        assert_eq!(manager.image_ids_sorted().len(), 2);
        manager.evict_at(&[(3, 11)]);
        assert_eq!(manager.image_ids_sorted().len(), 1);

        // The other protocols draw where the bytes are written: unchanged.
        let prepared = ImageProtocol::Iterm2.prepare_image(&png, 2, 7);
        let cells = manager.cells_at(&prepared, 3, 10);
        assert_eq!(cells[0].symbol(), prepared.cells()[0].symbol());
    }

    #[test]
    fn a_login_avatar_comes_from_the_url_the_api_gave() {
        // Bots have no `github.com/{login}.png`: the API's URL is used.
        remember_avatar_url(
            "Dependabot-Test[bot]",
            "https://avatars.githubusercontent.com/in/29110?v=4",
        );
        assert_eq!(
            login_avatar_url("dependabot-test[bot]"),
            "https://avatars.githubusercontent.com/in/29110?v=4&s=128"
        );
        // A login never seen in a response: the usual address.
        assert_eq!(
            login_avatar_url("someone-unseen"),
            "https://github.com/someone-unseen.png?size=128"
        );
        // Only https URLs are kept.
        remember_avatar_url("other-test", "http://example.com/a.png");
        assert!(login_avatar_url("other-test").starts_with("https://github.com/"));
    }

    #[test]
    fn empty_avatar_writes_do_not_create_cache_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("avatar.png");

        write_avatar_atomic(&path, Vec::new());

        assert!(!path.exists());
    }

    #[test]
    fn extract_avatar_url_does_not_use_committer_for_author_avatar() {
        let body = r#"{
            "author": null,
            "committer": { "avatar_url": "https://avatars.githubusercontent.com/u/1?v=4" }
        }"#;

        assert_eq!(extract_avatar_url(body), None);
    }

    #[test]
    fn indexed_colors_use_xterm_palette_for_avatar_backgrounds() {
        assert_eq!(
            ratatui_color_to_rgba(Color::Indexed(60)),
            [95, 95, 135, 255]
        );
        assert_eq!(
            ratatui_color_to_rgba(Color::Indexed(235)),
            [38, 38, 38, 255]
        );
    }

    #[test]
    fn avatar_cache_key_differs_for_selected_and_normal() {
        assert_ne!(
            AvatarManager::image_key("user@example.com", 1, false),
            AvatarManager::image_key("user@example.com", 1, true)
        );
    }

    #[test]
    fn cached_avatar_exists_only_for_non_empty_cache_files() {
        let temp = tempfile::tempdir().unwrap();
        let mut manager = AvatarManager::new(
            ImageProtocol::Iterm2,
            Vec::new(),
            Some("token".into()),
            None,
        );
        manager.cache_dir = temp.path().to_path_buf();

        let cached_path = manager.email_to_path("cached@example.com");
        fs::write(&cached_path, fallback_avatar_png("cached@example.com")).unwrap();
        let empty_path = manager.email_to_path("empty@example.com");
        fs::write(&empty_path, []).unwrap();

        assert!(manager.cached_avatar_exists("cached@example.com"));
        assert!(!manager.cached_avatar_exists("empty@example.com"));
        assert!(!manager.cached_avatar_exists("missing@example.com"));
    }
}
