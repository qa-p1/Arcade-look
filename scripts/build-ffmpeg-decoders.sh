#!/usr/bin/env bash
# A decoder-only FFmpeg for the Linux AppImage (premium plan: "Cut the 157 MB AppImage").
#
# Ubuntu's FFmpeg links every encoder, filter and network library it packages (x264, x265, SVT-AV1, codec2, speech
# recognition, ZeroMQ, ...); GStreamer's FFmpeg plugin (gst-libav) pulls all of them into the AppImage although Look
# only decodes local files. This builds the same FFmpeg version as the runner's packages, so the libraries keep their
# sonames and symbol versions, with all of FFmpeg's own decoders, demuxers and parsers and nothing external.
# scripts/slim-appimage.py --ffmpeg PREFIX puts these libraries in the AppDir instead of Ubuntu's.
#
#   scripts/build-ffmpeg-decoders.sh PREFIX
#
# The source is Ubuntu's own orig tarball for the installed libavcodec package.
set -euo pipefail

prefix=${1:?usage: build-ffmpeg-decoders.sh PREFIX}
version=$(dpkg-query -W -f '${Version}' "$(dpkg-query -W -f '${Package}\n' 'libavcodec[0-9]*' | grep -E '^libavcodec[0-9]+$' | head -1)")
upstream=${version#*:}
upstream=${upstream%%-*}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "FFmpeg $upstream (Ubuntu $version), decoders only, into $prefix"
curl -sSfL --retry 4 -o "$work/ffmpeg.tar.xz" \
  "http://archive.ubuntu.com/ubuntu/pool/universe/f/ffmpeg/ffmpeg_${upstream}.orig.tar.xz"
tar -xJf "$work/ffmpeg.tar.xz" -C "$work"
cd "$work/ffmpeg-$upstream"
./configure --prefix="$prefix" --enable-shared --disable-static --disable-programs --disable-doc \
  --disable-autodetect --disable-network --disable-encoders --disable-muxers --disable-devices \
  --disable-hwaccels --disable-protocols --enable-protocol=file --disable-filters \
  --enable-filter=yadif,scale,aresample,format,aformat,null,anull \
  --disable-postproc --enable-pic --disable-debug >/dev/null
make -j"$(nproc)" >/dev/null
make install >/dev/null
strip --strip-unneeded "$prefix"/lib/lib*.so.*.*
ls -la "$prefix"/lib/lib*.so.*.*
