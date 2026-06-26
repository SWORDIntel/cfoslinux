use anyhow::{Context, Result};
use cfos_core::{format_speed, CollectorSource, RateSample};
use std::f64::consts::TAU;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::connection::RequestConnection;
use x11rb::protocol::shape::{self, ConnectionExt as ShapeConnectionExt, SK};
use x11rb::protocol::xproto::{
    AtomEnum, BackingStore, ClipOrdering, ConfigureWindowAux, ConnectionExt, CreateGCAux,
    CreateWindowAux, EventMask, ImageFormat, PropMode, Rectangle, StackMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;
use x11rb::COPY_DEPTH_FROM_PARENT;

const WIDTH: u16 = 154;
const HEIGHT: u16 = 58;
const MARGIN: i16 = 18;
const REFRESH: Duration = Duration::from_millis(250);

fn main() -> Result<()> {
    let (connection, screen_num) = x11rb::connect(None).context(
        "cfos-overlay currently requires an X11 display; Wayland support is not implemented yet",
    )?;

    let screen = &connection.setup().roots[screen_num];
    let x = screen.width_in_pixels as i16 - WIDTH as i16 - MARGIN;
    let y = screen.height_in_pixels as i16 - (HEIGHT as i16 * 2) - MARGIN;

    let window = connection.generate_id()?;
    let gc = connection.generate_id()?;
    connection.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        screen.root,
        x,
        y,
        WIDTH,
        HEIGHT,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .event_mask(EventMask::EXPOSURE)
            .backing_store(BackingStore::WHEN_MAPPED),
    )?;
    connection.create_gc(gc, window, &CreateGCAux::new())?;
    set_always_on_top(&connection, window)?;
    apply_x11_shape(&connection, window)?;
    connection.map_window(window)?;
    connection.flush()?;

    let mut receiver = SampleReceiver::new();
    let mut sample = RateSample {
        rx_bps: 842.0 * 1024.0,
        tx_bps: 38.0 * 1024.0,
        interface: "dummy".to_string(),
        source: CollectorSource::Dummy,
    };
    let started = Instant::now();

    loop {
        while connection.poll_for_event()?.is_some() {}

        if let Some(next) = receiver.next_sample() {
            sample = next;
        } else if sample.source == CollectorSource::Dummy {
            sample = dummy_sample(started.elapsed());
        }

        let frame = draw_widget(&sample);
        connection.put_image(
            ImageFormat::Z_PIXMAP,
            window,
            gc,
            WIDTH,
            HEIGHT,
            0,
            0,
            0,
            screen.root_depth,
            &frame,
        )?;
        connection.flush()?;
        thread::sleep(REFRESH);
    }
}

fn set_always_on_top(connection: &RustConnection, window: u32) -> Result<()> {
    let state = intern_atom(connection, b"_NET_WM_STATE")?;
    let above = intern_atom(connection, b"_NET_WM_STATE_ABOVE")?;
    let skip_taskbar = intern_atom(connection, b"_NET_WM_STATE_SKIP_TASKBAR")?;
    let skip_pager = intern_atom(connection, b"_NET_WM_STATE_SKIP_PAGER")?;

    connection.change_property32(
        PropMode::REPLACE,
        window,
        state,
        AtomEnum::ATOM,
        &[above, skip_taskbar, skip_pager],
    )?;
    connection.configure_window(
        window,
        &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
    )?;
    Ok(())
}

fn apply_x11_shape(connection: &RustConnection, window: u32) -> Result<()> {
    // X11 gives the widget real curved corners through a bounding shape, and
    // supports click-through by giving the window an empty input shape.
    // Wayland compositors need layer-shell/input-region handling, which this
    // first MVP intentionally does not implement yet.
    if connection
        .extension_information(shape::X11_EXTENSION_NAME)?
        .is_some()
    {
        connection.shape_rectangles(
            shape::SO::SET,
            SK::BOUNDING,
            ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &rounded_shape_rectangles(),
        )?;
        connection.shape_rectangles(
            shape::SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )?;
    }
    Ok(())
}

fn rounded_shape_rectangles() -> Vec<Rectangle> {
    let mut rectangles = Vec::with_capacity(HEIGHT as usize);
    for y in 0..HEIGHT as i32 {
        let mut left = None;
        let mut right = 0;
        for x in 0..WIDTH as i32 {
            if rounded_rect_distance(x as f32, y as f32, WIDTH as f32, HEIGHT as f32, 13.0) <= 0.0 {
                left.get_or_insert(x);
                right = x;
            }
        }

        if let Some(left) = left {
            rectangles.push(Rectangle {
                x: left as i16,
                y: y as i16,
                width: (right - left + 1) as u16,
                height: 1,
            });
        }
    }
    rectangles
}

fn intern_atom(connection: &RustConnection, name: &[u8]) -> Result<u32> {
    Ok(connection.intern_atom(false, name)?.reply()?.atom)
}

struct SampleReceiver {
    reader: Option<BufReader<UnixStream>>,
}

impl SampleReceiver {
    fn new() -> Self {
        Self {
            reader: connect_socket().map(BufReader::new),
        }
    }

    fn next_sample(&mut self) -> Option<RateSample> {
        if self.reader.is_none() {
            self.reader = connect_socket().map(BufReader::new);
        }

        let reader = self.reader.as_mut()?;
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => {
                self.reader = None;
                None
            }
            Ok(_) => serde_json::from_str::<RateSample>(line.trim()).ok(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(_) => {
                self.reader = None;
                None
            }
        }
    }
}

fn connect_socket() -> Option<UnixStream> {
    let uid = std::env::var("UID").ok().or_else(|| {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status.lines().find_map(|line| {
                    line.strip_prefix("Uid:")
                        .and_then(|rest| rest.split_whitespace().next())
                        .map(str::to_string)
                })
            })
    })?;
    let path = format!("/run/user/{uid}/cfos/speed.sock");
    let stream = UnixStream::connect(path).ok()?;
    stream.set_nonblocking(true).ok()?;
    Some(stream)
}

fn dummy_sample(elapsed: Duration) -> RateSample {
    let t = elapsed.as_secs_f64();
    RateSample {
        rx_bps: (520.0 + 360.0 * ((t * TAU / 6.0).sin() + 1.0)) * 1024.0,
        tx_bps: (24.0 + 38.0 * ((t * TAU / 4.0).cos() + 1.0)) * 1024.0,
        interface: "dummy".to_string(),
        source: CollectorSource::Dummy,
    }
}

fn draw_widget(sample: &RateSample) -> Vec<u8> {
    let mut pixels = vec![0; WIDTH as usize * HEIGHT as usize * 4];
    for y in 0..HEIGHT as i32 {
        for x in 0..WIDTH as i32 {
            let color = pixel_color(x, y);
            put_pixel(&mut pixels, x, y, color);
        }
    }

    let rx = format!("v {}", format_speed(sample.rx_bps));
    let tx = format!("^ {}", format_speed(sample.tx_bps));
    draw_text(&mut pixels, 16, 13, &rx, [242, 251, 255]);
    draw_text(&mut pixels, 16, 34, &tx, [242, 251, 255]);
    pixels
}

fn pixel_color(x: i32, y: i32) -> [u8; 3] {
    let inside =
        rounded_rect_distance(x as f32, y as f32, WIDTH as f32, HEIGHT as f32, 13.0) <= 0.0;
    if !inside {
        return [0, 0, 0];
    }

    let edge = rounded_rect_distance(x as f32, y as f32, WIDTH as f32, HEIGHT as f32, 12.0);
    if edge > -1.5 {
        return [190, 235, 255];
    }

    let t = y as f32 / (HEIGHT - 1) as f32;
    let mut color = if t < 0.28 {
        lerp([98, 199, 255], [22, 137, 232], t / 0.28)
    } else if t < 0.70 {
        lerp([22, 137, 232], [10, 94, 184], (t - 0.28) / 0.42)
    } else {
        lerp([10, 94, 184], [8, 59, 120], (t - 0.70) / 0.30)
    };

    let center_highlight = (1.0 - ((y as f32 - 16.0).abs() / 20.0)).clamp(0.0, 1.0) * 30.0;
    color[0] = color[0].saturating_add(center_highlight as u8);
    color[1] = color[1].saturating_add(center_highlight as u8);
    color[2] = color[2].saturating_add(center_highlight as u8);
    color
}

fn rounded_rect_distance(x: f32, y: f32, width: f32, height: f32, radius: f32) -> f32 {
    let px = x - width / 2.0;
    let py = y - height / 2.0;
    let qx = px.abs() - (width / 2.0 - radius);
    let qy = py.abs() - (height / 2.0 - radius);
    qx.max(qy).min(0.0) + ((qx.max(0.0)).powi(2) + (qy.max(0.0)).powi(2)).sqrt() - radius
}

fn lerp(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
    ]
}

fn put_pixel(pixels: &mut [u8], x: i32, y: i32, rgb: [u8; 3]) {
    if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 {
        return;
    }
    let offset = (y as usize * WIDTH as usize + x as usize) * 4;
    pixels[offset] = rgb[2];
    pixels[offset + 1] = rgb[1];
    pixels[offset + 2] = rgb[0];
    pixels[offset + 3] = 0;
}

fn draw_text(pixels: &mut [u8], x: i32, y: i32, text: &str, color: [u8; 3]) {
    draw_text_shadow(pixels, x + 1, y + 1, text);
    let mut cursor = x;
    for ch in text.chars() {
        draw_char(pixels, cursor, y, ch, color);
        cursor += 8;
    }
}

fn draw_text_shadow(pixels: &mut [u8], x: i32, y: i32, text: &str) {
    let mut cursor = x;
    for ch in text.chars() {
        draw_char(pixels, cursor, y, ch, [5, 38, 77]);
        cursor += 8;
    }
}

fn draw_char(pixels: &mut [u8], x: i32, y: i32, ch: char, color: [u8; 3]) {
    for (row, bits) in glyph(ch).iter().enumerate() {
        for col in 0..5 {
            if bits & (1 << (4 - col)) != 0 {
                let px = x + col;
                let py = y + row as i32;
                put_pixel(pixels, px, py, color);
                put_pixel(pixels, px + 1, py, color);
                put_pixel(pixels, px, py + 1, color);
                put_pixel(pixels, px + 1, py + 1, color);
            }
        }
    }
}

fn glyph(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b00001, 0b00001, 0b11110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        's' => [
            0b00000, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        'v' => [
            0b00000, 0b10001, 0b10001, 0b10001, 0b01010, 0b01010, 0b00100,
        ],
        '^' => [
            0b00100, 0b01010, 0b10001, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
        ' ' => [0; 7],
        _ => [
            0b11111, 0b10001, 0b00110, 0b00110, 0b00110, 0b10001, 0b11111,
        ],
    }
}
