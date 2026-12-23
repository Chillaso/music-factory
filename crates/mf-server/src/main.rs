use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use mf_audio::{Live, LiveOptions};
use mf_server::{Studio, router};

/// Motor de Music Factory: audio, MIDI, API y MCP en tu ordenador.
#[derive(Parser)]
#[command(version)]
struct Args {
    #[arg(long, default_value_t = 7777)]
    port: u16,
    /// Carpeta de canciones. Manda sobre la elegida en la web [por defecto: la elegida o, si no,
    /// MusicFactory en tu carpeta personal]
    #[arg(long)]
    projects: Option<PathBuf>,
    /// Bloque de audio en frames. Bajarlo quita retraso, pero hay auriculares USB que dejan de
    /// sonar en todo el sistema si se les piden bloques pequeños.
    #[arg(long, default_value_t = 512)]
    buffer: u32,
    /// Origen web permitido además de localhost, por ejemplo https://mi-web.example
    #[arg(long)]
    allow_origin: Vec<String>,
    /// Arranca sin tarjeta de sonido.
    #[arg(long)]
    no_audio: bool,
    /// Arranca sin teclados MIDI.
    #[arg(long)]
    no_midi: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let fixed = args.projects.is_some();
    let home = match args.projects {
        Some(dir) => dir,
        None => std::env::home_dir()
            .context("indica --projects")?
            .join("MusicFactory"),
    };
    let options = LiveOptions {
        audio: !args.no_audio,
        midi: !args.no_midi,
        buffer: args.buffer,
    };
    let live = Live::start(options).context("no puedo abrir el audio (prueba con --no-audio)")?;
    println!("Audio: {} a {} Hz", live.output.device, live.output.rate);
    let studio = Arc::new(Studio::open(home, fixed, live)?);
    println!("Canciones: {}", studio.songs_folder().display());

    // Solo escucha en este equipo: todavía no hay autenticación para abrirlo a la red.
    let address = ("127.0.0.1", args.port);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("el puerto {} está ocupado; usa --port", args.port))?;
    println!(
        "API: http://127.0.0.1:{0}/api/state\nMCP: http://127.0.0.1:{0}/mcp",
        args.port
    );
    let shutdown = async { drop(tokio::signal::ctrl_c().await) };
    tokio::select! {
        result = axum::serve(listener, router(studio, args.allow_origin)) => result?,
        () = shutdown => {}
    }
    Ok(())
}
