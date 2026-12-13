#!/usr/bin/env python3
"""Make the Linux AppImage smaller (premium plan: "Cut the 157 MB AppImage"), then repack it.

Tauri's bundler copies every GStreamer plugin the build machine has, with all their libraries. A file previewer
plays local files in WebKit and needs only demuxers, parsers, decoders, converters and audio output. This drops the
plugins it never uses (speech synthesis, encoders and muxers, capture devices, network streaming, visualisers, MIDI
synthesizers, vendor SDK plugins), then removes the libraries in usr/lib that nothing left in the AppDir links to.
A library that nothing linked to before the cut is loaded at run time (dlopen) and always stays.

    python3 scripts/slim-appimage.py "src-tauri/target/release/bundle/appimage/Arcade Look.AppDir" \\
        --repack src-tauri/target/release/bundle/appimage/*.AppImage

--ffmpeg PREFIX first puts a decoder-only FFmpeg of the same version (scripts/build-ffmpeg-decoders.sh) in place of
Ubuntu's libraries, which drags in 70 libraries (139 MB) of encoders, filters and network code nothing else needs.

--repack rebuilds that AppImage from the slimmed AppDir with the linuxdeploy AppImage plugin Tauri downloaded
(~/.cache/tauri). --dry-run lists what would go. Stdlib only.
"""
from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

# GStreamer plugins (file names without "libgst" and ".so") a previewer of local files never uses. A denylist, not
# an allowlist: a plugin this list doesn't know stays, so playback never loses something it needs.
UNUSED_PLUGINS = {
    # Speech synthesis (the flite voices alone are 17 MB).
    "flite", "festival",
    # Encoders, muxers and taggers: Look only plays.
    "lame", "twolame", "voaacenc", "voamrwbenc", "x264", "x265", "svtav1", "rav1e", "openh264", "mpeg2enc",
    "mplex", "wavenc", "y4menc", "dvbsubenc", "subenc", "asfmux", "mpegpsmux", "mpegtsmux", "xingmux", "id3tag",
    "lc3", "ldac", "openaptx", "sbc", "siren", "codec2json", "encoding", "transcode", "camerabin", "avtp",
    # Capture devices, screen and network sources.
    "1394", "dc1394", "decklink", "dvb", "video4linux2", "v4l2codecs", "uvcgadget", "uvch264", "ximagesrc",
    "cdparanoia", "resindvd", "openni2", "rfbsrc", "pcapparse", "vmnc",
    # Network streaming and real-time communication.
    "rtsp", "rtp", "rtpmanager", "rtpmanagerbad", "rtponvif", "rtmp", "rtmp2", "srt", "srtp", "sctp", "webrtc",
    "webrtcdsp", "dtls", "rist", "udp", "tcp", "shout2", "neonhttpsrc", "curl", "dash", "hls", "smoothstreaming",
    "adaptivedemux2", "netsim", "sdpelem", "ipcpipeline", "inter", "proxy", "unixfd", "shm",
    # Visualisers, effects and analysis.
    "goom", "goom2k1", "libvisual", "monoscope", "audiovisualizers", "spectrum", "effectv", "frei0r",
    "gaudieffects", "geometrictransform", "coloreffects", "faceoverlay", "ladspa", "lv2", "soundtouch",
    "removesilence", "chromaprint", "zbar", "zxing", "qroverlay", "analyticsoverlay", "bs2b", "freeverb",
    "cutter", "spandsp", "dtmf", "teletext", "accurip", "smpte", "shapewipe", "videobox", "audiolatency",
    "navigationtest", "videotestsrc", "audiotestsrc", "debug", "basedebug", "debugutilsbad", "coretracers",
    # MIDI synthesizers (Look doesn't preview MIDI).
    "fluidsynthmidi", "wildmidi", "midi",
    # Text-mode and framebuffer sinks, other sound servers.
    "aasink", "cacasink", "directfb", "fbdevsink", "kms", "jack", "openal", "oss4", "ossaudio",
    # Vendor SDKs (Intel Media SDK/oneVPL, NVIDIA): VA-API stays for hardware decoding.
    "msdk", "qsv", "nvcodec",
}


def elf(path: Path) -> bool:
    try:
        with path.open("rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def needed(path: Path) -> set[str]:
    out = subprocess.run(["readelf", "-d", str(path)], capture_output=True, text=True).stdout
    names = set()
    for line in out.splitlines():
        if "(NEEDED)" in line and "[" in line:
            names.add(line.split("[", 1)[1].split("]", 1)[0])
    return names


def size(paths) -> int:
    return sum(p.stat().st_size for p in paths if p.is_file() and not p.is_symlink())


def elves(appdir: Path) -> list[Path]:
    return [p for p in appdir.rglob("*") if p.is_file() and not p.is_symlink() and elf(p)]


def referenced(appdir: Path) -> set[str]:
    """Every library name some ELF file in the AppDir links to."""
    return set().union(*(needed(p) for p in elves(appdir)))


def swap_ffmpeg(appdir: Path, prefix: Path) -> list[str]:
    """Replaces the AppDir's FFmpeg libraries by the same sonames from `prefix`; returns the names replaced."""
    lib = appdir / "usr/lib"
    done = []
    for ours in sorted((prefix / "lib").glob("lib*.so.*")):
        if ours.is_symlink() or ours.name.count(".so.") != 1:
            continue
        soname = next((line.split("[", 1)[1].split("]", 1)[0] for line in
                       subprocess.run(["readelf", "-d", str(ours)], capture_output=True, text=True).stdout.splitlines()
                       if "(SONAME)" in line), None)
        target = lib / soname if soname else None
        if target is None or not target.exists():
            continue
        target.unlink()
        shutil.copy2(ours, target)
        done.append(soname)
    return done


def plan(appdir: Path, referenced_before: set[str] | None = None) -> tuple[list[Path], list[Path]]:
    """The plugin files and top-level libraries to remove. `referenced_before`: the library names linked to
    before any change (a library nothing linked to then is loaded at run time and stays)."""
    lib = appdir / "usr/lib"
    plugin_dirs = [d for d in (lib / "gstreamer-1.0", lib / "x86_64-linux-gnu/gstreamer-1.0") if d.is_dir()]
    plugins = [p for d in plugin_dirs for p in d.glob("libgst*.so")
               if p.name[len("libgst"):-len(".so")] in UNUSED_PLUGINS]
    drop = set(plugins)
    top = {p.name: p for p in lib.iterdir() if p.is_file() and elf(p)}
    everything = elves(appdir)
    deps = {p: needed(p) for p in everything}
    if referenced_before is None:
        referenced_before = set().union(*deps.values()) if deps else set()
    # Roots: every ELF outside usr/lib's top level that stays, plus top-level libraries nothing linked to
    # (loaded at run time, so they and what they need must stay).
    roots = [p for p in everything if p not in drop and (p.parent != lib or p.name not in referenced_before)]
    keep: set[str] = set()
    stack = [d for r in roots for d in deps.get(r, ())]
    while stack:
        name = stack.pop()
        if name in keep:
            continue
        keep.add(name)
        if name in top:
            stack.extend(deps.get(top[name], ()))
    libs = [p for name, p in top.items() if name not in keep and name in referenced_before]
    # Symlinks in usr/lib pointing at a removed library go too.
    gone = {p.name for p in libs}
    links = [p for p in lib.iterdir() if p.is_symlink() and os.readlink(p).split("/")[-1] in gone]
    return sorted(plugins), sorted(libs) + sorted(links)


def repack(appdir: Path, output: Path, plugin: Path) -> None:
    appdir = appdir.resolve()
    output = output.resolve()
    plugin = plugin.resolve()
    tmp = output.with_suffix(".slim-tmp")
    env = dict(os.environ, APPIMAGE_EXTRACT_AND_RUN="1", ARCH="x86_64", LDAI_OUTPUT=str(tmp))
    env.pop("OUTPUT", None)
    subprocess.run([str(plugin), "--appdir", str(appdir)], check=True, env=env, cwd=output.parent)
    os.replace(tmp, output)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("appdir", type=Path)
    ap.add_argument("--repack", type=Path, help="the AppImage to rebuild from the slimmed AppDir")
    ap.add_argument("--plugin", type=Path, default=Path.home() / ".cache/tauri/linuxdeploy-plugin-appimage.AppImage")
    ap.add_argument("--ffmpeg", type=Path, help="prefix of a decoder-only FFmpeg build of the same version")
    ap.add_argument("--dry-run", action="store_true")
    args = ap.parse_args()
    if not (args.appdir / "usr/lib").is_dir():
        sys.exit(f"{args.appdir} is not an AppDir")
    before = referenced(args.appdir)
    if args.ffmpeg and not args.dry_run:
        swapped = swap_ffmpeg(args.appdir, args.ffmpeg)
        if not swapped:
            sys.exit(f"{args.ffmpeg} has no FFmpeg library the AppDir bundles (another version?)")
        print("Decoder-only FFmpeg: " + ", ".join(swapped))
    plugins, libs = plan(args.appdir, before)
    print(f"Unused GStreamer plugins: {len(plugins)} ({size(plugins) / 1e6:.1f} MB)")
    print(f"Libraries nothing needs any more: {len(libs)} ({size(libs) / 1e6:.1f} MB)")
    for p in libs:
        print(f"  {p.name}")
    if args.dry_run:
        return
    for p in plugins + libs:
        p.unlink()
    # The plugin registry cache would list the removed plugins; GStreamer rebuilds it on first run.
    for cache in args.appdir.rglob("registry.*.bin"):
        cache.unlink()
    if args.repack:
        before = args.repack.stat().st_size
        repack(args.appdir, args.repack, args.plugin)
        after = args.repack.stat().st_size
        print(f"{args.repack.name}: {before / 2**20:.1f} MiB -> {after / 2**20:.1f} MiB")


if __name__ == "__main__":
    main()
