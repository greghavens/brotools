# Source from repository root on native Bazzite x86_64 with runtime-only ALSA.
if ! pkg-config --exists alsa && test -f /usr/lib64/libasound.so.2; then
    mkdir -p .local/alsa
    ln -sfn /usr/lib64/libasound.so.2 .local/alsa/libasound.so
    cat > .local/alsa/alsa.pc <<PC
Name: alsa
Description: System ALSA runtime for pre-generated Rust bindings
Version: $(rpm -q --qf '%{VERSION}' alsa-lib.x86_64)
Libs: -L${PWD}/.local/alsa -lasound
PC
    export PKG_CONFIG_PATH="$PWD/.local/alsa${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
fi
