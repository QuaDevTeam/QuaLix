#!/usr/bin/env bash
# Run in a fresh build directory. The four upstream trees are unmodified.
set -e -o pipefail
src=$1
out=$2
target=$3
jobs=$4
prefix="$PWD/deps"
mkdir -p "$out" dav-build vpx-build ff-build "$prefix"
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
unset PKG_CONFIG_PATH
cmake_args=()
meson_args=()
ff_args=()
suffix=
case "$target" in
    aarch64-apple-darwin) vpx=arm64-darwin20-gcc ;;
    x86_64-apple-darwin) vpx=x86_64-darwin20-gcc ;;
    aarch64-unknown-linux-gnu) vpx=arm64-linux-gcc ;;
    x86_64-unknown-linux-gnu) vpx=x86_64-linux-gcc ;;
    x86_64-pc-windows-gnu)
        cross=x86_64-w64-mingw32
        suffix=.exe
        vpx=x86_64-win64-gcc
        cmake_args=(-DCMAKE_SYSTEM_NAME=Windows "-DCMAKE_C_COMPILER=$cross-gcc" "-DCMAKE_RC_COMPILER=$cross-windres")
        cat > windows.ini <<EOF
[binaries]
c = '$cross-gcc'
ar = '$cross-ar'
strip = '$cross-strip'
windres = '$cross-windres'
[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
EOF
        meson_args=(--cross-file "$PWD/windows.ini")
        ff_args=(--enable-cross-compile "--cross-prefix=$cross-" --target-os=mingw32 --arch=x86_64 --extra-ldflags=-static)
        ;;
    *) echo "unsupported importer build target: $target" >&2; exit 1 ;;
esac

cmake -G Ninja -S "$src/zlib" -B z-build -DCMAKE_BUILD_TYPE=Release \
    "-DCMAKE_INSTALL_PREFIX=$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DZLIB_BUILD_TESTING=OFF -DZLIB_BUILD_SHARED=OFF "${cmake_args[@]}"
cmake --build z-build --parallel "$jobs"
cmake --install z-build
if [[ -n "$suffix" ]]; then
    # zlib's MinGW static target installs libzs.a, while its pkg-config file requests -lz.
    ln -sf libzs.a "$prefix/lib/libz.a"
fi

meson setup dav-build "$src/dav1d" --prefix="$prefix" --libdir=lib \
    --buildtype=release --default-library=static -Denable_tools=false \
    -Denable_examples=false -Denable_tests=false -Denable_docs=false "${meson_args[@]}"
meson compile -C dav-build -j "$jobs"
meson install -C dav-build

(
    cd vpx-build
    if [[ -n "$suffix" ]]; then export CROSS="$cross-"; fi
    "$src/libvpx/configure" --target="$vpx" --prefix="$prefix" \
        --disable-shared --enable-pic --enable-runtime-cpu-detect --enable-vp9-highbitdepth \
        --disable-examples --disable-docs --disable-tools --disable-unit-tests \
        --disable-vp8-encoder --disable-vp9-encoder
    make -j"$jobs"
    make install
)

cd ff-build
"$src/ffmpeg/configure" --disable-autodetect --disable-gpl --disable-nonfree \
    --disable-version3 --disable-shared --enable-static --disable-debug --disable-doc \
    --disable-network --disable-avdevice --disable-ffplay --disable-encoders --enable-encoder=pam \
    --disable-muxers --enable-muxer=image2pipe --disable-filters \
    --enable-filter=bwdif,format,fps,lutrgb,premultiply_dynamic,scale,setparams,setpts,transpose,vflip,hflip,rotate \
    --enable-libdav1d --enable-libvpx --enable-zlib --pkg-config=pkg-config --pkg-config-flags=--static \
    "--extra-cflags=-I$prefix/include" "--extra-ldflags=-L$prefix/lib" "${ff_args[@]}"
for component in BWDIF_FILTER LUTRGB_FILTER PREMULTIPLY_DYNAMIC_FILTER SCALE_FILTER PAM_ENCODER IMAGE2PIPE_MUXER LIBDAV1D_DECODER \
    LIBVPX_VP8_DECODER LIBVPX_VP9_DECODER H264_DECODER HEVC_DECODER PNG_DECODER; do
    grep -qx "CONFIG_$component=yes" ffbuild/config.mak || { echo "missing $component" >&2; exit 1; }
done
make -j"$jobs" "ffmpeg$suffix" "ffprobe$suffix"
cp "ffmpeg$suffix" "ffprobe$suffix" "$out/"
