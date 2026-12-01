use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
    thread,
};

use ansi_term::Colour::{Green, Red};
use docopt::Docopt;
use log::error;
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Deserialize;

use rust_cast::{
    CastDevice, ChannelMessage,
    channels::{
        heartbeat::HeartbeatResponse,
        media::{LoadOptions, Media, StatusEntry, StreamType, Track},
        receiver::CastDeviceApp,
    },
};

const SERVICE_TYPE: &str = "_googlecast._tcp.local.";
const DEFAULT_DESTINATION_ID: &str = "receiver-0";

const USAGE: &str = "
Usage: rust-caster [-v] [-h] [-a <address>] [-p <port>] [-i | -r <app to run> | -s <app to stop> | --stop-current | [-m <media handle> [--media-type <media type>] [--media-stream-type <stream type>] [--media-subtitles <subtitles>] [--media-app <media app>]] | [--media-volume <level> | --media-mute| --media-unmute | --media-pause | --media-play | --media-stop | --media-seek <time>] [--media-app <media app>]]

Options:
    -a, --address <address>                 Cast device network address.
    -p, --port <port>                       Cast device network port. [default: 8009]
    -r, --run <app_to_run>                  Run the app with specified id/name.
    -s, --stop <app_to_stop>                Stops the app with specified id/name.
        --stop-current                      Stops currently active app.
    -i, --info                              Returns the info about the receiver.
    -m, --media <media_handle>              Media handle (URL or local file path for image, audio or video, URL token for youtube video etc.) to load on the Cast connected device. Local files are served to the Cast device over HTTP.
        --media-type <media_type>           Type of the media to load (guessed from the extension for local files).
        --media-app <media_app>             Media app to use for streaming. [default: default]
        --media-stream-type <stream_type>   Media stream type to use (buffered, live or none). [default: none]
        --media-subtitles <subtitles>       Subtitles to show with the media: local SRT/WebVTT file path (served to the Cast device over HTTP) or WebVTT URL.
        --media-volume <level>              Media volume level.
        --media-mute                        Mute cast device.
        --media-unmute                      Unmute cast device.
        --media-pause                       Pause currently active media in the app that is passed in `--media-app`.
        --media-play                        Play currently paused media in the app that is passed in `--media-app`.
        --media-stop                        Stops currently active media in the app that is passed in `--media-app`.
        --media-seek <time>                 Sets the current position in the media stream in the app that is passed in `--media-app`.
    -v, --verbose                           Toggle verbose output.
    -h, --help                              Print this help menu.
";

#[derive(Debug, Deserialize)]
struct Args {
    flag_address: Option<String>,
    flag_port: u16,
    flag_run: Option<String>,
    flag_stop: Option<String>,
    flag_stop_current: bool,
    flag_info: Option<String>,
    flag_media: Option<String>,
    flag_media_type: Option<String>,
    flag_media_app: String,
    flag_media_stream_type: String,
    flag_media_subtitles: Option<String>,
    flag_media_volume: Option<f32>,
    flag_media_mute: bool,
    flag_media_unmute: bool,
    flag_media_pause: bool,
    flag_media_play: bool,
    flag_media_stop: bool,
    flag_media_seek: Option<f32>,
}

fn print_info(device: &CastDevice) {
    let status = device.receiver.get_status().unwrap();

    println!(
        "\n{} {}",
        Green.paint("Number of apps run:"),
        Red.paint(status.applications.len().to_string())
    );
    for i in 0..status.applications.len() {
        println!(
            "{}{}{}{}{}{}{}{}{}",
            Green.paint("App#"),
            Green.paint(i.to_string()),
            Green.paint(": "),
            Red.paint(status.applications[i].display_name.as_str()),
            Red.paint(" ("),
            Red.paint(status.applications[i].app_id.as_str()),
            Red.paint(")"),
            Red.paint(" - "),
            Red.paint(status.applications[i].status_text.as_str())
        );
    }

    if let Some(level) = status.volume.level {
        println!(
            "{} {}",
            Green.paint("Volume level:"),
            Red.paint(level.to_string())
        );
    }

    if let Some(muted) = status.volume.muted {
        println!(
            "{} {}\n",
            Green.paint("Muted:"),
            Red.paint(muted.to_string())
        );
    }
}

fn run_app(device: &CastDevice, app_to_run: &CastDeviceApp) {
    let app = device.receiver.launch_app(app_to_run).unwrap();

    println!(
        "{}{}{}{}{}{}{}",
        Green.paint("The following application has been run: "),
        Red.paint(app.display_name),
        Red.paint(" ("),
        Red.paint(app.app_id),
        Red.paint(")"),
        Red.paint(" - "),
        Red.paint(app.status_text)
    );
}

fn stop_app(device: &CastDevice, app_to_run: &CastDeviceApp) {
    let status = device.receiver.get_status().unwrap();

    let app = status
        .applications
        .iter()
        .find(|app| &CastDeviceApp::from_str(app.app_id.as_str()).unwrap() == app_to_run);

    match app {
        Some(app) => {
            device.receiver.stop_app(app.session_id.as_str()).unwrap();

            println!(
                "{}{}{}{}{}{}{}",
                Green.paint("The following application has been stopped: "),
                Red.paint(app.display_name.as_str()),
                Red.paint(" ("),
                Red.paint(app.app_id.as_str()),
                Red.paint(")"),
                Red.paint(" - "),
                Red.paint(app.status_text.as_str())
            );
        }
        None => {
            println!(
                "{} `{}` {}",
                Green.paint("Application"),
                Red.paint(app_to_run.to_string()),
                Green.paint("is not run!")
            );
        }
    }
}

fn stop_current_app(device: &CastDevice) {
    let status = device.receiver.get_status().unwrap();
    match status.applications.first() {
        Some(app) => {
            device.receiver.stop_app(app.session_id.as_str()).unwrap();

            println!(
                "{}{}{}{}{}{}{}",
                Green.paint("The following application has been stopped: "),
                Red.paint(app.display_name.as_str()),
                Red.paint(" ("),
                Red.paint(app.app_id.as_str()),
                Red.paint(")"),
                Red.paint(" - "),
                Red.paint(app.status_text.as_str())
            );
        }
        None => println!("{}", Green.paint("There are no applications active!")),
    }
}

/// Converts SRT subtitles to WebVTT, the text track format supported by the Default Media Receiver.
/// WebVTT input is returned as is.
fn to_webvtt(subtitles: &str) -> String {
    let subtitles = subtitles
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n");
    if subtitles.starts_with("WEBVTT") {
        return subtitles;
    }

    let mut vtt = String::from("WEBVTT\n\n");
    for line in subtitles.lines() {
        // SRT uses `,` as the milliseconds separator in cue timings, WebVTT uses `.`.
        if line.contains("-->") {
            vtt.push_str(&line.replace(',', "."));
        } else {
            vtt.push_str(line);
        }
        vtt.push('\n');
    }
    vtt
}

/// Content served to the Cast device by the local HTTP server.
enum Content {
    /// In-memory content (e.g. subtitles converted to WebVTT).
    Bytes(Vec<u8>),
    /// Local file, streamed from disk.
    File(PathBuf),
}

/// A resource served by the local HTTP server.
struct Resource {
    content_type: String,
    content: Content,
}

impl Resource {
    /// Local media file (e.g. a video), streamed from disk with support for range requests so that
    /// the Cast device can seek.
    fn media_file(path: &Path) -> Resource {
        if let Err(e) = File::open(path) {
            panic!("Could not open media file `{}`: {}", path.display(), e);
        }

        Resource {
            content_type: media_content_type(path).to_string(),
            content: Content::File(path.to_path_buf()),
        }
    }

    /// Local SRT or WebVTT subtitles file, served as WebVTT.
    fn subtitles_file(path: &Path) -> Resource {
        let subtitles = std::fs::read(path).unwrap_or_else(|e| {
            panic!("Could not read subtitles file `{}`: {}", path.display(), e)
        });

        Resource {
            content_type: "text/vtt; charset=utf-8".to_string(),
            content: Content::Bytes(to_webvtt(&String::from_utf8_lossy(&subtitles)).into_bytes()),
        }
    }

    fn len(&self) -> io::Result<u64> {
        match &self.content {
            Content::Bytes(bytes) => Ok(bytes.len() as u64),
            Content::File(path) => Ok(std::fs::metadata(path)?.len()),
        }
    }

    /// Writes the `[start, end]` (inclusive) byte range of the content to `writer`.
    fn write_range(&self, writer: &mut impl Write, start: u64, end: u64) -> io::Result<()> {
        match &self.content {
            Content::Bytes(bytes) => writer.write_all(&bytes[start as usize..=end as usize]),
            Content::File(path) => {
                let mut file = File::open(path)?;
                file.seek(SeekFrom::Start(start))?;
                io::copy(&mut file.take(end - start + 1), writer).map(|_| ())
            }
        }
    }
}

/// Guesses the content type of a local media file from its extension.
fn media_content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    match extension.as_deref() {
        // Matroska isn't officially supported by Cast devices, but most of them play it when its
        // codecs are supported, as long as it's announced with a supported content type.
        Some("mp4" | "m4v" | "mov" | "mkv") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("m4a" | "aac") => "audio/mp4",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("wav") => "audio/wav",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Parses the value of an HTTP `Range` header for content of `total` bytes.
///
/// Returns `Ok(None)` when the header should be ignored and the full content served, `Ok(Some(..))`
/// with the inclusive byte range to serve, or `Err(())` when the range can't be satisfied.
fn parse_range(header: &str, total: u64) -> Result<Option<(u64, u64)>, ()> {
    // Only single byte ranges are supported, the first one is used if several are requested.
    let Some(range) = header.trim().strip_prefix("bytes=") else {
        return Ok(None);
    };
    let Some((start, end)) = range.split(',').next().unwrap().trim().split_once('-') else {
        return Ok(None);
    };

    let range = match (start.parse::<u64>(), end.parse::<u64>()) {
        // `bytes=<start>-<end>`.
        (Ok(start), Ok(end)) if start <= end => (start, end.min(total.saturating_sub(1))),
        // `bytes=<start>-`.
        (Ok(start), Err(_)) if end.is_empty() => (start, total.saturating_sub(1)),
        // `bytes=-<suffix length>`.
        (Err(_), Ok(suffix)) if start.is_empty() && suffix > 0 => {
            (total.saturating_sub(suffix), total.saturating_sub(1))
        }
        _ => return Ok(None),
    };

    if range.0 >= total {
        return Err(());
    }

    Ok(Some(range))
}

/// Minimal HTTP server, serving local files to the Cast device on the local network interface used
/// to reach it.
struct LocalServer {
    listener: TcpListener,
    resources: HashMap<String, Resource>,
}

impl LocalServer {
    fn new(cast_device_address: &str, cast_device_port: u16) -> LocalServer {
        // Find the local address the Cast device can reach us at (no packets are actually sent).
        let device_ip = IpAddr::from_str(cast_device_address).unwrap_or_else(|_| {
            panic!(
                "Serving local files requires the Cast device IP address, got `{}`",
                cast_device_address
            )
        });
        let bind_address = if device_ip.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = UdpSocket::bind(bind_address).unwrap();
        socket
            .connect(SocketAddr::new(device_ip, cast_device_port))
            .unwrap();
        let local_ip = socket.local_addr().unwrap().ip();

        LocalServer {
            listener: TcpListener::bind(SocketAddr::new(local_ip, 0)).unwrap(),
            resources: HashMap::new(),
        }
    }

    /// Registers a resource at `/<name>` and returns its URL.
    fn add(&mut self, name: &str, resource: Resource) -> String {
        let url = format!("http://{}/{}", self.listener.local_addr().unwrap(), name);
        println!(
            "{} {}",
            Green.paint("Serving local file at:"),
            Red.paint(&url)
        );
        self.resources.insert(format!("/{}", name), resource);
        url
    }

    /// Starts serving the registered resources in the background.
    fn start(self) {
        let resources = Arc::new(self.resources);
        let listener = self.listener;

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // One thread per connection, so that streaming media doesn't block other requests
                // (e.g. subtitles, or a new range request after seeking).
                let resources = Arc::clone(&resources);
                thread::spawn(move || {
                    if let Err(e) = handle_request(stream, &resources) {
                        // The Cast device routinely drops connections, e.g. when seeking.
                        log::debug!("Error while serving local file: {}", e);
                    }
                });
            }
        });
    }
}

fn handle_request(stream: TcpStream, resources: &HashMap<String, Resource>) -> io::Result<()> {
    let mut reader = BufReader::new(&stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;

    let mut range_header = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("range")
        {
            range_header = Some(value.trim().to_string());
        }
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    let mut writer = BufWriter::new(&stream);

    const COMMON_HEADERS: &str = "Access-Control-Allow-Origin: *\r\n\
                                  Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
                                  Access-Control-Allow-Headers: *\r\n\
                                  Connection: close\r\n";

    let resource = match resources.get(path) {
        Some(resource) if matches!(method, "GET" | "HEAD" | "OPTIONS") => resource,
        Some(_) => {
            write!(
                writer,
                "HTTP/1.1 405 Method Not Allowed\r\n{COMMON_HEADERS}Content-Length: 0\r\n\r\n"
            )?;
            return writer.flush();
        }
        None => {
            write!(
                writer,
                "HTTP/1.1 404 Not Found\r\n{COMMON_HEADERS}Content-Length: 0\r\n\r\n"
            )?;
            return writer.flush();
        }
    };

    if method == "OPTIONS" {
        write!(
            writer,
            "HTTP/1.1 204 No Content\r\n{COMMON_HEADERS}Content-Length: 0\r\n\r\n"
        )?;
        return writer.flush();
    }

    let total = resource.len()?;
    let range = match range_header.map(|header| parse_range(&header, total)) {
        Some(Ok(range)) => range,
        None => None,
        Some(Err(())) => {
            write!(
                writer,
                "HTTP/1.1 416 Range Not Satisfiable\r\n{COMMON_HEADERS}\
                 Content-Range: bytes */{total}\r\nContent-Length: 0\r\n\r\n"
            )?;
            return writer.flush();
        }
    };

    let (status, start, end) = match range {
        Some((start, end)) => ("206 Partial Content", start, end),
        None => ("200 OK", 0, total.saturating_sub(1)),
    };
    let length = if total == 0 { 0 } else { end - start + 1 };

    write!(
        writer,
        "HTTP/1.1 {status}\r\n{COMMON_HEADERS}\
         Content-Type: {}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\n",
        resource.content_type
    )?;
    if range.is_some() {
        write!(writer, "Content-Range: bytes {start}-{end}/{total}\r\n")?;
    }
    write!(writer, "\r\n")?;

    if method == "GET" && length > 0 {
        resource.write_range(&mut writer, start, end)?;
    }

    writer.flush()
}

fn play_media(
    device: &CastDevice,
    app_to_run: &CastDeviceApp,
    media: String,
    media_type: String,
    media_stream_type: StreamType,
    subtitles_url: Option<String>,
) {
    let app = device.receiver.launch_app(app_to_run).unwrap();

    device
        .connection
        .connect(app.transport_id.as_str())
        .unwrap();

    const SUBTITLES_TRACK_ID: u32 = 1;

    let tracks = subtitles_url.map(|url| {
        vec![Track::subtitles(
            SUBTITLES_TRACK_ID,
            url,
            "text/vtt".to_string(),
        )]
    });
    let options = LoadOptions {
        active_track_ids: tracks.as_ref().map(|_| vec![SUBTITLES_TRACK_ID]),
        ..LoadOptions::default()
    };

    let status = device
        .media
        .load_with_opts(
            app.transport_id.as_str(),
            app.session_id.as_str(),
            &Media {
                content_id: media,
                content_type: media_type,
                stream_type: media_stream_type,
                duration: None,
                metadata: None,
                tracks,
            },
            options,
        )
        .unwrap();

    for i in 0..status.entries.len() {
        println!(
            "{}{}{}",
            Green.paint("Media#"),
            Green.paint(i.to_string()),
            Green.paint(": ")
        );
        println!(
            "{} {}",
            Green.paint("Playback rate:"),
            Red.paint(status.entries[i].playback_rate.to_string())
        );
        println!(
            "{} {}",
            Green.paint("Player state:"),
            Red.paint(status.entries[i].player_state.to_string())
        );

        if let Some(time) = status.entries[i].current_time {
            println!(
                "{} {}",
                Green.paint("Current time:"),
                Red.paint(time.to_string())
            );
        }

        if let Some(ref media) = status.entries[i].media {
            println!(
                "{} {}",
                Green.paint("Content Id:"),
                Red.paint(media.content_id.as_str())
            );
            println!(
                "{} {}",
                Green.paint("Stream type:"),
                Red.paint(media.stream_type.to_string())
            );
            println!(
                "{} {}",
                Green.paint("Content type:"),
                Red.paint(media.content_type.as_str())
            );

            if let Some(duration) = media.duration {
                println!(
                    "{} {}",
                    Green.paint("Duration:"),
                    Red.paint(duration.to_string())
                );
            }
        }
    }
}

fn discover() -> Option<(String, u16)> {
    let mdns = ServiceDaemon::new().expect("Failed to create mDNS daemon.");

    let receiver = mdns
        .browse(SERVICE_TYPE)
        .expect("Failed to browse mDNS services.");

    while let Ok(event) = receiver.recv() {
        match event {
            ServiceEvent::ServiceResolved(info) => {
                let mut addresses = info
                    .get_addresses()
                    .iter()
                    .map(|address| address.to_string())
                    .collect::<Vec<_>>();
                println!(
                    "{}{}",
                    Green.paint("Resolved a new service: "),
                    Red.paint(format!(
                        "{} ({})",
                        info.get_fullname(),
                        addresses.join(", ")
                    ))
                );

                // Based on mDNS crate code we should have at least one address available.
                return Some((addresses.remove(0), info.get_port()));
            }
            other_event => {
                println!(
                    "{}{}",
                    Green.paint("Received other service event: "),
                    Red.paint(format!("{:?}", other_event))
                );
            }
        }
    }
    None
}

fn main() {
    env_logger::init();

    let args: Args = Docopt::new(USAGE)
        .and_then(|d| d.deserialize())
        .unwrap_or_else(|e| e.exit());

    let (address, port) = match args.flag_address {
        Some(address) => (address, args.flag_port),
        None => {
            println!("Cast Device address is not specified, trying to discover...");
            discover().unwrap_or_else(|| {
                println!("No Cast device discovered, please specify device address explicitly.");
                std::process::exit(1);
            })
        }
    };

    let cast_device = match CastDevice::connect_without_host_verification(address.as_str(), port) {
        Ok(cast_device) => cast_device,
        Err(err) => panic!("Could not establish connection with Cast Device: {:?}", err),
    };

    cast_device
        .connection
        .connect(DEFAULT_DESTINATION_ID.to_string())
        .unwrap();
    cast_device.heartbeat.ping().unwrap();

    // Information about cast device.
    if args.flag_info.is_some() {
        return print_info(&cast_device);
    }

    // Run specific application.
    if let Some(app) = args.flag_run {
        return run_app(&cast_device, &CastDeviceApp::from_str(&app).unwrap());
    }

    // Stop specific application.
    if let Some(app) = args.flag_stop {
        return stop_app(&cast_device, &CastDeviceApp::from_str(&app).unwrap());
    }

    // Stop currently active application.
    if args.flag_stop_current {
        return stop_current_app(&cast_device);
    }

    // Adjust volume level.
    if let Some(level) = args.flag_media_volume {
        let volume = cast_device.receiver.set_volume(level).unwrap();
        println!(
            "{}{}",
            Green.paint("Volume level has been set to: "),
            Red.paint(volume.level.unwrap_or(level).to_string())
        );
        return;
    }

    // Mute/unmute cast device.
    if args.flag_media_mute || args.flag_media_unmute {
        let mute_or_unmute = args.flag_media_mute;
        let volume = cast_device.receiver.set_volume(mute_or_unmute).unwrap();
        println!(
            "{}{}",
            Green.paint("Cast device is muted: "),
            Red.paint(volume.muted.unwrap_or(mute_or_unmute).to_string())
        );
        return;
    }

    // Manage media session playback (play, pause, stop and seek).
    if args.flag_media_pause
        || args.flag_media_play
        || args.flag_media_stop
        || args.flag_media_seek.is_some()
    {
        let app_to_manage = CastDeviceApp::from_str(args.flag_media_app.as_str()).unwrap();
        let status = cast_device.receiver.get_status().unwrap();

        let app = status
            .applications
            .iter()
            .find(|app| CastDeviceApp::from_str(app.app_id.as_str()).unwrap() == app_to_manage);

        match app {
            Some(app) => {
                cast_device
                    .connection
                    .connect(app.transport_id.as_str())
                    .unwrap();

                let status = cast_device
                    .media
                    .get_status(app.transport_id.as_str(), None)
                    .unwrap();
                let status = status.entries.first().unwrap();

                let mut status_entry: Option<StatusEntry> = None;

                if args.flag_media_pause {
                    status_entry = Some(
                        cast_device
                            .media
                            .pause(app.transport_id.as_str(), status.media_session_id)
                            .unwrap(),
                    );
                } else if args.flag_media_play {
                    status_entry = Some(
                        cast_device
                            .media
                            .play(app.transport_id.as_str(), status.media_session_id)
                            .unwrap(),
                    );
                } else if args.flag_media_stop {
                    status_entry = Some(
                        cast_device
                            .media
                            .stop(app.transport_id.as_str(), status.media_session_id)
                            .unwrap(),
                    );
                } else if args.flag_media_seek.is_some() {
                    status_entry = Some(
                        cast_device
                            .media
                            .seek(
                                app.transport_id.as_str(),
                                status.media_session_id,
                                Some(args.flag_media_seek.unwrap()),
                                None,
                            )
                            .unwrap(),
                    );
                }

                if let Some(status_entry) = status_entry {
                    println!("{}", Green.paint("Media:"));
                    println!(
                        "{} {}",
                        Green.paint("Playback rate:"),
                        Red.paint(status_entry.playback_rate.to_string())
                    );
                    println!(
                        "{} {}",
                        Green.paint("Player state:"),
                        Red.paint(status_entry.player_state.to_string())
                    );

                    if let Some(time) = status_entry.current_time {
                        println!(
                            "{} {}",
                            Green.paint("Current time:"),
                            Red.paint(time.to_string())
                        );
                    }

                    if let Some(ref media) = status_entry.media {
                        println!(
                            "{} {}",
                            Green.paint("Content Id:"),
                            Red.paint(media.content_id.as_str())
                        );
                        println!(
                            "{} {}",
                            Green.paint("Stream type:"),
                            Red.paint(media.stream_type.to_string())
                        );
                        println!(
                            "{} {}",
                            Green.paint("Content type:"),
                            Red.paint(media.content_type.as_str())
                        );

                        if let Some(duration) = media.duration {
                            println!(
                                "{} {}",
                                Green.paint("Duration:"),
                                Red.paint(duration.to_string())
                            );
                        }
                    }
                }
            }
            None => {
                println!(
                    "{} `{}` {}",
                    Green.paint("Application"),
                    Red.paint(app_to_manage.to_string()),
                    Green.paint("is not run!")
                );
            }
        }
        return;
    }

    // Play media and keep connection.
    if let Some(media) = args.flag_media {
        // Local files are served to the Cast device by a local HTTP server.
        let mut local_server: Option<LocalServer> = None;

        let (media, media_type) = if Path::new(&media).is_file() {
            let resource = Resource::media_file(Path::new(&media));
            let media_type = args
                .flag_media_type
                .unwrap_or_else(|| resource.content_type.clone());
            let extension = Path::new(&media)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("bin")
                .to_ascii_lowercase();
            let url = local_server
                .get_or_insert_with(|| LocalServer::new(&address, port))
                .add(&format!("media.{}", extension), resource);
            (url, media_type)
        } else {
            (media, args.flag_media_type.unwrap_or_default())
        };

        let media_stream_type = match args.flag_media_stream_type.as_str() {
            value @ "buffered" | value @ "live" | value @ "none" => {
                StreamType::from_str(value).unwrap()
            }
            _ => panic!("Unsupported stream type {}!", args.flag_media_stream_type),
        };

        let subtitles_url = args.flag_media_subtitles.map(|subtitles| {
            if subtitles.starts_with("http://") || subtitles.starts_with("https://") {
                subtitles
            } else {
                local_server
                    .get_or_insert_with(|| LocalServer::new(&address, port))
                    .add(
                        "subtitles.vtt",
                        Resource::subtitles_file(Path::new(&subtitles)),
                    )
            }
        });

        if let Some(local_server) = local_server {
            local_server.start();
        }

        play_media(
            &cast_device,
            &CastDeviceApp::from_str(args.flag_media_app.as_str()).unwrap(),
            media,
            media_type,
            media_stream_type,
            subtitles_url,
        );

        loop {
            match cast_device.receive() {
                Ok(ChannelMessage::Heartbeat(response)) => {
                    println!("[Heartbeat] {:?}", response);

                    if let HeartbeatResponse::Ping = response {
                        cast_device.heartbeat.pong().unwrap();
                    }
                }

                Ok(ChannelMessage::Connection(response)) => println!("[Connection] {:?}", response),
                Ok(ChannelMessage::Media(response)) => println!("[Media] {:?}", response),
                Ok(ChannelMessage::Receiver(response)) => println!("[Receiver] {:?}", response),
                Ok(ChannelMessage::Raw(response)) => println!(
                    "Support for the following message type is not yet supported: {:?}",
                    response
                ),

                Err(error) => error!("Error occurred while receiving message {}", error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SRT with a BOM, CRLF line endings, a multi-line cue and a comma in the cue text.
    const SRT: &str = "\u{feff}1\r\n00:00:01,000 --> 00:00:04,500\r\nHello, world!\r\n\r\n2\r\n00:00:05,250 --> 00:00:07,000\r\nSecond line\r\nwith two lines\r\n";

    const EXPECTED_VTT: &str = "WEBVTT\n\n1\n00:00:01.000 --> 00:00:04.500\nHello, world!\n\n2\n00:00:05.250 --> 00:00:07.000\nSecond line\nwith two lines\n";

    /// Fake "video": 100 ASCII bytes, so that byte ranges are easy to check.
    fn video_bytes() -> String {
        (0..100).map(|i| (b'a' + (i % 26) as u8) as char).collect()
    }

    fn temp_file(name: &str, content: &str) -> PathBuf {
        // Unique per call, tests run in parallel.
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust_caster_test_{}_{}_{}",
            std::process::id(),
            id,
            name
        ));
        std::fs::write(&path, content).unwrap();
        path
    }

    /// Sends an HTTP request and returns the response head and body.
    fn http_request(url: &str, method: &str, headers: &str) -> (String, String) {
        let (host, path) = url
            .strip_prefix("http://")
            .and_then(|rest| rest.split_once('/'))
            .unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        write!(
            stream,
            "{method} /{path} HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.to_string(), body.to_string())
    }

    /// Starts a local server (on loopback) with a video and subtitles, returns their URLs.
    fn start_server() -> (String, String) {
        let video = temp_file("video.mkv", &video_bytes());
        let subtitles = temp_file("subtitles.srt", SRT);

        let mut server = LocalServer::new("127.0.0.1", 8009);
        let video_url = server.add("media.mkv", Resource::media_file(&video));
        let subtitles_url = server.add("subtitles.vtt", Resource::subtitles_file(&subtitles));
        server.start();

        // Subtitles are read in memory, the video is streamed from disk and must stay.
        std::fs::remove_file(&subtitles).unwrap();

        (video_url, subtitles_url)
    }

    #[test]
    fn converts_srt_to_webvtt() {
        assert_eq!(EXPECTED_VTT, to_webvtt(SRT));
    }

    #[test]
    fn keeps_webvtt_as_is() {
        assert_eq!(EXPECTED_VTT, to_webvtt(EXPECTED_VTT));
    }

    #[test]
    fn guesses_media_content_type() {
        assert_eq!("video/mp4", media_content_type(Path::new("a/movie.MKV")));
        assert_eq!("video/mp4", media_content_type(Path::new("movie.mp4")));
        assert_eq!("video/webm", media_content_type(Path::new("movie.webm")));
        assert_eq!("audio/mpeg", media_content_type(Path::new("song.mp3")));
        assert_eq!(
            "application/octet-stream",
            media_content_type(Path::new("unknown"))
        );
    }

    #[test]
    fn parses_range_header() {
        assert_eq!(Ok(Some((10, 19))), parse_range("bytes=10-19", 100));
        assert_eq!(Ok(Some((10, 99))), parse_range("bytes=10-", 100));
        assert_eq!(Ok(Some((90, 99))), parse_range("bytes=-10", 100));
        assert_eq!(Ok(Some((0, 99))), parse_range("bytes=-500", 100));
        assert_eq!(Ok(Some((95, 99))), parse_range("bytes=95-500", 100));
        assert_eq!(Ok(Some((0, 0))), parse_range("bytes=0-0, 5-6", 100));
        assert_eq!(Err(()), parse_range("bytes=100-", 100));
        assert_eq!(Err(()), parse_range("bytes=0-", 0));
        assert_eq!(Ok(None), parse_range("bytes=20-10", 100));
        assert_eq!(Ok(None), parse_range("items=0-10", 100));
        assert_eq!(Ok(None), parse_range("bytes=abc", 100));
    }

    #[test]
    fn serves_srt_as_webvtt_over_http() {
        let (_, url) = start_server();
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        assert!(url.ends_with("/subtitles.vtt"), "{url}");

        // Several requests: the receiver may fetch the track more than once.
        for _ in 0..2 {
            let (head, body) = http_request(&url, "GET", "");
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
            assert!(
                head.contains("Content-Type: text/vtt; charset=utf-8"),
                "{head}"
            );
            assert!(head.contains("Access-Control-Allow-Origin: *"), "{head}");
            assert!(
                head.contains(&format!("Content-Length: {}", EXPECTED_VTT.len())),
                "{head}"
            );
            assert_eq!(EXPECTED_VTT, body);
        }

        let (head, body) = http_request(&url, "HEAD", "");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert_eq!("", body);
    }

    #[test]
    fn serves_video_with_range_requests() {
        let (url, _) = start_server();
        let video = video_bytes();

        // Full content.
        let (head, body) = http_request(&url, "GET", "");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert!(head.contains("Content-Type: video/mp4"), "{head}");
        assert!(head.contains("Accept-Ranges: bytes"), "{head}");
        assert!(head.contains("Content-Length: 100"), "{head}");
        assert_eq!(video, body);

        // Range, as sent when seeking.
        let (head, body) = http_request(&url, "GET", "Range: bytes=10-19\r\n");
        assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
        assert!(head.contains("Content-Range: bytes 10-19/100"), "{head}");
        assert!(head.contains("Content-Length: 10"), "{head}");
        assert_eq!(&video[10..20], body);

        // Open-ended and suffix ranges, with a lowercase header name.
        let (head, body) = http_request(&url, "GET", "range: bytes=95-\r\n");
        assert!(head.contains("Content-Range: bytes 95-99/100"), "{head}");
        assert_eq!(&video[95..], body);
        let (head, body) = http_request(&url, "GET", "Range: bytes=-3\r\n");
        assert!(head.contains("Content-Range: bytes 97-99/100"), "{head}");
        assert_eq!(&video[97..], body);

        // Range past the end.
        let (head, body) = http_request(&url, "GET", "Range: bytes=100-\r\n");
        assert!(head.starts_with("HTTP/1.1 416"), "{head}");
        assert!(head.contains("Content-Range: bytes */100"), "{head}");
        assert_eq!("", body);

        // HEAD returns headers only.
        let (head, body) = http_request(&url, "HEAD", "Range: bytes=0-9\r\n");
        assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
        assert!(head.contains("Content-Length: 10"), "{head}");
        assert_eq!("", body);
    }

    #[test]
    fn handles_unknown_paths_methods_and_preflight() {
        let (url, _) = start_server();
        let base = url.trim_end_matches("media.mkv");

        let (head, _) = http_request(&format!("{base}other.mp4"), "GET", "");
        assert!(head.starts_with("HTTP/1.1 404 Not Found"), "{head}");

        let (head, _) = http_request(&url, "POST", "");
        assert!(
            head.starts_with("HTTP/1.1 405 Method Not Allowed"),
            "{head}"
        );

        let (head, body) = http_request(&url, "OPTIONS", "");
        assert!(head.starts_with("HTTP/1.1 204 No Content"), "{head}");
        assert!(head.contains("Access-Control-Allow-Origin: *"), "{head}");
        assert_eq!("", body);
    }

    #[test]
    fn idle_connection_does_not_block_other_requests() {
        let (url, subtitles_url) = start_server();
        let host = url
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap();

        // A connection that never sends its request, like a stalled stream.
        let _idle = TcpStream::connect(host).unwrap();

        let (head, body) = http_request(&subtitles_url, "GET", "");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert_eq!(EXPECTED_VTT, body);
    }
}
