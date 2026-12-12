# Builds the GOLF plugin for VLC 3.
#
#   make                 for this machine; needs VLC's plugin headers
#                        (libvlccore-dev, vlc-devel) and pkg-config
#   make windows         a 64-bit Windows DLL, cross-compiled with MinGW;
#                        needs VLC_INCLUDE and VLCCORE, as below
#
# Variables:
#   VLC_CFLAGS, VLC_LIBS  how to compile against and link to VLC; from
#                         pkg-config unless given
#   VLC_INCLUDE           (windows) the folder holding vlc_common.h
#   VLCCORE               (windows) libvlccore.dll from the VLC to run in
#   CARGO                 the cargo to build the renderer with

CARGO ?= cargo
ROOT := ../..
INCLUDE := $(ROOT)/crates/golf-capi/include
WARNINGS := -std=gnu11 -O2 -Wall -Wextra

VLC_CFLAGS ?= $(shell pkg-config --cflags vlc-plugin)
VLC_LIBS ?= $(shell pkg-config --libs vlc-plugin)

MINGW ?= x86_64-w64-mingw32-gcc
WINDOWS_TARGET := x86_64-pc-windows-gnu

.PHONY: all windows clean

all: libgolf_plugin.so

libgolf_plugin.so: golf_vlc.c $(INCLUDE)/golf.h
	$(CARGO) rustc --release -p golf-capi --lib --crate-type staticlib
	$(CC) $(WARNINGS) -fPIC -shared -o $@ golf_vlc.c -I$(INCLUDE) $(VLC_CFLAGS) \
		$(ROOT)/target/release/libgolf_capi.a $(VLC_LIBS) -lpthread -lm -ldl

windows: libgolf_plugin.dll

libgolf_plugin.dll: golf_vlc.c $(INCLUDE)/golf.h
	@test -n "$(VLC_INCLUDE)" -a -n "$(VLCCORE)" || { echo "set VLC_INCLUDE and VLCCORE; see the top of this file"; exit 1; }
	$(CARGO) rustc --release -p golf-capi --lib --crate-type staticlib --target $(WINDOWS_TARGET)
	$(MINGW) $(WARNINGS) -shared -o $@ golf_vlc.c -I$(INCLUDE) -I$(VLC_INCLUDE) \
		-D__PLUGIN__ -D_FILE_OFFSET_BITS=64 -D_WIN32_WINNT=0x0601 \
		$(ROOT)/target/$(WINDOWS_TARGET)/release/libgolf_capi.a "$(VLCCORE)" \
		-static-libgcc -lkernel32 -lntdll -luserenv -lws2_32 -ldbghelp -lsynchronization -lbcrypt -ladvapi32

clean:
	rm -f libgolf_plugin.so libgolf_plugin.dll
