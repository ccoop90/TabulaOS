#!/bin/bash
# Builds the graphics library for the phone's Adreno 750: build-mesa.sh OUTPUT [WORK]
# Turnip is Mesa's Vulkan driver for this chip. It speaks to Android's kernel driver (KGSL), and Zink
# makes OpenGL of it. mesa-kgsl.patch lets it put pictures into memory that it shares with the X
# server, instead of sending each through the server's socket.
#
# OUTPUT gets lib/ and share/ of /usr/local/lib/tabula-graphics. The phone's other files for it, which
# are not free to pass on, go beside them: modules/msm_kgsl.ko and firmware/{gmu_gen70900.bin,
# gen70900_sqe.fw,gen70900_aqe.fw,gen70900_zap.mbn}, from LineageOS's vendor_dlkm and vendor images.
#
# Needs meson 1.5, ninja, glslangValidator, flex, bison, python3-mako and -yaml, g++-aarch64-linux-gnu,
# and in MOBILE_OS_SYSROOT the development files of libdrm, libX11, libXext, libXfixes, libXxf86vm,
# libxcb (with dri3, present, sync, shm, randr, xfixes, glx, keysyms), libxshmfence, libexpat, zlib,
# zstd, libglvnd and libudev for ARM64.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
output=${1:?usage: build-mesa.sh OUTPUT [WORK]}
work=${2:-$(mktemp -d)}
sysroot=${MOBILE_OS_SYSROOT:-$HOME/mobile-os-build/rootfs}
version=26.3.3
sum=36d5dd6f96244ceb3ab27e93cd20da63c8c57800151d032955d4d7adc81df025
prefix=/usr/local/lib/tabula-graphics

mkdir -p "$work" "$output"
archive=$work/mesa-$version.tar.xz
[ -e "$archive" ] || curl -fsSL -o "$archive" "https://archive.mesa3d.org/mesa-$version.tar.xz"
echo "$sum  $archive" | sha256sum --check --quiet
rm -rf "$work/mesa-$version" "$work/build" "$work/out"
tar -C "$work" -xf "$archive"
patch -d "$work/mesa-$version" -p1 < "$here/mesa-kgsl.patch"

# The phone's cores have SVE2, but its kernel does not allow it. A Cortex-A78 is the same without.
arguments="'--sysroot=$sysroot','-mcpu=cortex-a78','-Wno-psabi'"
links="'--sysroot=$sysroot','-Wl,-rpath,$prefix/lib','-Wl,-rpath-link,$sysroot/usr/lib/aarch64-linux-gnu'"
cat > "$work/cross.ini" <<END
[binaries]
c = 'aarch64-linux-gnu-gcc'
cpp = 'aarch64-linux-gnu-g++'
ar = 'aarch64-linux-gnu-gcc-ar'
strip = 'aarch64-linux-gnu-strip'
pkg-config = 'pkg-config'
[properties]
sys_root = '$sysroot'
pkg_config_libdir = '$sysroot/usr/lib/aarch64-linux-gnu/pkgconfig:$sysroot/usr/share/pkgconfig'
needs_exe_wrapper = true
[built-in options]
c_args = [$arguments]
cpp_args = [$arguments]
c_link_args = [$links]
cpp_link_args = [$links]
[host_machine]
system = 'linux'
cpu_family = 'aarch64'
cpu = 'armv8'
endian = 'little'
END
meson setup "$work/build" "$work/mesa-$version" --cross-file "$work/cross.ini" \
    --prefix="$prefix" --libdir=lib -Dbuildtype=release -Dplatforms=x11 \
    -Dvulkan-drivers=freedreno -Dgallium-drivers=freedreno,zink -Dfreedreno-kmds=kgsl,msm \
    -Dllvm=disabled -Dglvnd=enabled -Dglx=dri -Degl=enabled -Dgbm=enabled -Dgles1=disabled \
    -Dgles2=enabled -Dvideo-codecs= -Dtools= -Dvalgrind=disabled -Dlibunwind=disabled \
    -Dlmsensors=disabled -Dgallium-va=disabled -Dgallium-rusticl=false -Dbuild-tests=false
ninja -C "$work/build"
DESTDIR=$work/out ninja -C "$work/build" install > /dev/null

# Only what programs load. The subprojects that Mesa brings along are for its tools.
built=$work/out$prefix
rm -rf "$output/lib" "$output/share"
mkdir -p "$output/lib/gbm" "$output/share/glvnd/egl_vendor.d" "$output/share/vulkan/icd.d"
for name in libEGL_mesa.so.0 "libgallium-$version.so" libgbm.so.1 libvulkan_freedreno.so gbm/dri_gbm.so; do
    install -m 0644 "$(readlink -f "$built/lib/$name")" "$output/lib/$name"
    aarch64-linux-gnu-strip "$output/lib/$name"
done
cp -r "$built/share/drirc.d" "$output/share/"
sed "s#\"libEGL_mesa.so.0\"#\"$prefix/lib/libEGL_mesa.so.0\"#" \
    "$built/share/glvnd/egl_vendor.d/50_mesa.json" > "$output/share/glvnd/egl_vendor.d/50_mesa.json"
cp "$built"/share/vulkan/icd.d/freedreno_icd.*.json "$output/share/vulkan/icd.d/freedreno_icd.json"
echo "built: $output"
