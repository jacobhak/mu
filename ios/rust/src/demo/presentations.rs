use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::present::{Embedded, Item, ItemKind, Presented, Thumb};
use serde_json::{Value, json};

// A wide latency plot and a tall status panel. Test data only; the sample host has no filesystem or URL access.
const LATENCY: &str = "iVBORw0KGgoAAAANSUhEUgAAAUAAAACwCAIAAADxFyBQAAAACXBIWXMAAAABAAAAAQBPJcTWAAADRklEQVR4nO3dvWpUCRiA4WSzIqQRMY1w2LRaKF7Q1gtLSJuLSBuELRa2sfNmJI11ZDojNskWWQQLbyBxPib7Zp7nAr7vNC9nDudndq+ub3aApl/u+wCAnydgCBMwhAkYwgQMYQKGMAFDmIAhTMAQJmAIEzCECRjCBAxhAoYwAUOYgCFMwBAmYAgTMIQJGMIEDGEChjABQ5iAIUzAECZgCBMwhAkYwgQMYQKGMAFDmIAhTMAQ9uvUoIvV5dQoePAOl4ORObtX1zcjg77tPBqZA9tgb+e/kTljZ+CpAwJuzzUwhAkYwgQMYQKGMAFDmIAhTMAQJmAIEzCECRjCBAxhY89C39X5/szLD6//9Qw22+veAj59e7b+kJOj4/WHQJef0BAmYAgTMIQJGMIEDGEChjABQ5iAIUzAECZgCBMwhAkYwgQMYQKGMAFDmIAhTMAQJmAIG/ukzsXqcmrU7a2+fnnyeeYPymGTDpeDkTljAS/L86lRd1j69NnyePNrYX0zH2McC3hv6IA2s/f3f/5af/XJ0bFvYnK/XANDmIAhTMAQJmAIEzCECRjCBAxh9/bnZtvMXWimOANDmIAhTMAQ5hp467gCf0icgSFMwBAmYAgTMIQJGMIEDGEChjD3gdmo8/1HI3Pchf5BwGzU6duz9YecHB2vP+Rh8BMawgQMYQKGMAFDmIAhTMAQJmAIEzCECRjCBAxhY49SXqwup0bd3urrlyefbza/1/Zt3j7icDkYmTMW8LI8nxp1h6VPny2PN7/W9q3ePmTmZYyxgPeGDqiy1/bi9ld//Ln+6vfv/n7xv3kXyjUwhAkYwgQMYQKGMAFDmIAhTMAQJmAIEzCECRjCBAxhAoYwAUOYgCFMwBAmYAgTMIQJGMIEDGEChjABQ5iAIUzAECZgCBMwhAkYwgQMYQKGMAFDmIAhTMAQtnt1PfNP5x8+fhqZA9vgzcvfRuY4A0PY2BkY2DxnYAgTMIQJGMIEDGEChjABQ5iAIUzAECZgCBMwhAkYwgQMYQKGMAFDmIAhTMAQJmAIEzCECRjCBAxhAoYwAUOYgCFMwBAmYAgTMIQJGMIEDGEChjABQ5iAIUzAECZgCBMwhAkYwgQMYQKGsO/jAGUVIX7/PAAAAABJRU5ErkJggg==";
const PANEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAJAAAADACAIAAABkqn0YAAAACXBIWXMAAAABAAAAAQBPJcTWAAAC/0lEQVR4nO3cMWpUURSA4VEsIvYiEVK5BlsbKxsbO0sXEAiKixADqazsdAE2Vja2WYYQC7GVWJpaIcyE917u//y+ejLz4OfcO4Tk3Nh/8HBDx83rfgB2I1iMYDGCxQgWI1iMYDGCxQgWI1iMYDGCxQgWI1iMYDGCxQgWI1iMYDG3tn/pwaMn8z3Hf+7b189bvtKExQgWI1iMYDGCxQgWI1iMYDGCxezwm47LPX/19Mo/+/HNp6keY/VMWMxkEzaH+7+/nZycXPdT7ObZ67ezvr8JixEsRrCYoe+ws72Dua+EHBMWI1iMYDGCxQgWM/S3xP3zHwt8yvfbdxf4lKkMHezC0dHRrO9/fHw86/tPzpEYI1jM0Efixe3y8t2HeT8jdYFtTFiOYDGCxUx2h/m7jGWYsBjBYgSLESxGsBjBYgSLESxGsBjBYgSLESxmh1/+np6ezvcc/7l7W79yh2D3zn9e4VGYliMxRrAYwWIEixEsRrAYwWIEixEsxlbtIdiqvVqCxQgWI1iMYDGCxQgWI1iMYDG2aseYsJih93QUt2r/5fDw8GzvYMI3NGExgsUIFjP0HbaGrdqTXmAbE5YjWIxgMYLFCBYz9LfEZbZqb2OczdtDB9vMv1V7S7Nvst2aIzFGsJihj8QltmrXmLAYwWIEi7FVO8aExQgWI1iMYDGCxQgWI1iMYDGCxQgWI1iMYDG2ag/BVu3VciTGCBYjWIxgMYLFCBYjWIxgMYLF2Ko9BFu1V0uwGMFiBIsRLEawGMFiBIsRLGay/8D88uLOlX/28ftfUz3G6pmwmKH3dIy8Vfu6VqWasBjBYgSLGfoOW8NW7amZsBjBYgSLESxGsJihvyUuuVV7nL3Zlxs62GbBrdqVXbWOxBjBYoY+Em3V/pcJixEsRrCYye4wf5exDBMWI1iMYDGCxQgWI1iMYDGCxQgWI1iMYDGCxdiqPQRbtVfLkRgjWIxgMYLFCBYjWIxgMYLFCBYjWIxgMYLFCBYjWIxgMX8AB/1Yr4ZQLTkAAAAASUVORK5CYII=";
const REPORT: &str = "# Cache rollout\n\nThe warm cache cut p95 latency from **142 ms** to **51 ms** over six runs.\n\n![Six latency runs](latency.png)\n\n## What to watch\n\n- Watch for cache misses after an instance restarts.\n- Keep an eye on the queue during busy periods.\n\n![Outside illustration](https://example.invalid/never-load.png)\n\nThe [dashboard reference](file:///tmp/not-on-device) is included as text.\n\n## Follow-up\n\nCompare again after the next deploy.";

pub(super) fn chart_calls() -> [Value; 5] {
    [
        json!({"kind":"line", "title":"Latency over six runs", "series":[
            {"name":"Warm p95 (ms)", "points":[[1,142],[2,105],[3,88],[4,83],[5,68],[6,51]]},
            {"name":"Warm p50 (ms)", "points":[[1,62],[2,55],[3,43],[4,36],[5,33],[6,27]]}
        ]}),
        json!({"kind":"scatter", "title":"Load versus latency", "series":[
            {"name":"Requests", "points":[[10,36],[21,52],[17,49],[35,64],[31,55],[43,81],[55,99]]}
        ]}),
        json!({"kind":"time", "title":"Throughput this week", "series":[
            {"name":"Requests/s", "points":[["2026-12-14",64],["2026-12-15",77],["2026-12-16",76],["2026-12-17",95]]}
        ]}),
        json!({"kind":"bar", "title":"Time saved by stage", "bars":[
            {"label":"Decode", "value":16},{"label":"Lookup", "value":44},{"label":"Write", "value":5}
        ]}),
        json!({"kind":"spark", "title":"Cache hit rate", "values":[40,41,53,64,61,72,81,75,90,90,97]}),
    ]
}

pub(super) fn record() -> Presented {
    let picture = |title: &str, caption: &str, path: &str, blob: &str, thumb: &str, width, height, data: &str| Item {
        kind: ItemKind::Image,
        title: title.into(),
        caption: caption.into(),
        path: path.into(),
        blob: blob.repeat(64),
        bytes: STANDARD.decode(data).unwrap().len() as u64,
        mime: "image/png".into(),
        width,
        height,
        thumb: Some(Thumb { blob: thumb.repeat(64), width, height, mime: "image/png".into() }),
        images: vec![],
    };
    let latency = picture("Latency after caching", "Six cold-to-warm runs", "latency.png", "a", "b", 320, 176, LATENCY);
    let panel = picture("Status panel", "Queue pressure at the end of the run", "panel.png", "c", "d", 144, 192, PANEL);
    let report = Item {
        kind: ItemKind::Report,
        title: "Latency report".into(),
        caption: "Results and follow-up checks".into(),
        path: "latency.md".into(),
        blob: "e".repeat(64),
        bytes: REPORT.len() as u64,
        mime: "text/markdown".into(),
        width: 0,
        height: 0,
        thumb: None,
        images: vec![Embedded {
            src: latency.path.clone(),
            blob: latency.blob.clone(),
            bytes: latency.bytes,
            mime: latency.mime.clone(),
            width: latency.width,
            height: latency.height,
            thumb: latency.thumb.clone().unwrap(),
        }],
    };
    Presented { items: vec![latency, panel, report], notes: vec![] }
}

pub(super) fn image_bytes(blob: &str) -> Option<String> {
    match blob.as_bytes() {
        [b'a' | b'b', ..] if blob == "a".repeat(64) || blob == "b".repeat(64) => Some(LATENCY.into()),
        [b'c' | b'd', ..] if blob == "c".repeat(64) || blob == "d".repeat(64) => Some(PANEL.into()),
        [b'e', ..] if blob == "e".repeat(64) => Some(STANDARD.encode(REPORT)),
        _ => None,
    }
}
