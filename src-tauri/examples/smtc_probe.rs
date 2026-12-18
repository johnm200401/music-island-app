//! Dev probe: dump what every SMTC session exposes (run with
//! `cargo run --example smtc_probe`). Not part of the app.

use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;

fn main() -> windows::core::Result<()> {
    let mgr = Manager::RequestAsync()?.join()?;
    let sessions = mgr.GetSessions()?;
    println!("sessions: {}", sessions.Size()?);
    for s in sessions {
        println!("--- app: {}", s.SourceAppUserModelId()?);
        let p = s.TryGetMediaPropertiesAsync()?.join()?;
        println!(
            "title={:?} artist={:?} album={:?} thumb={}",
            p.Title()?.to_string(),
            p.Artist()?.to_string(),
            p.AlbumTitle()?.to_string(),
            p.Thumbnail().is_ok()
        );
        let t = s.GetTimelineProperties()?;
        println!(
            "timeline: pos={}ms start={}ms end={}ms min_seek={}ms max_seek={}ms last_updated={}",
            t.Position()?.Duration / 10_000,
            t.StartTime()?.Duration / 10_000,
            t.EndTime()?.Duration / 10_000,
            t.MinSeekTime()?.Duration / 10_000,
            t.MaxSeekTime()?.Duration / 10_000,
            t.LastUpdatedTime()?.UniversalTime
        );
        let info = s.GetPlaybackInfo()?;
        let c = info.Controls()?;
        println!(
            "status={:?} play={} pause={} toggle={} next={} prev={} position={}",
            info.PlaybackStatus()?,
            c.IsPlayEnabled()?,
            c.IsPauseEnabled()?,
            c.IsPlayPauseToggleEnabled()?,
            c.IsNextEnabled()?,
            c.IsPreviousEnabled()?,
            c.IsPlaybackPositionEnabled()?
        );
    }
    Ok(())
}
