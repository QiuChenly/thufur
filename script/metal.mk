# Persistent objects and compiler-generated header dependencies for the backend.
.PHONY: all
all: $(OUTPUT)/libthufur_render_metal.dylib

SOURCES := $(wildcard src/graphics/metal/*.m)
OBJECTS := $(patsubst src/graphics/metal/%.m,$(OUTPUT)/objects/%.o,$(SOURCES))
CFLAGS := -O2 -flto=thin -g0 -mmacosx-version-min=14.0 -fobjc-arc \
    -Wall -Wextra -Werror -fvisibility=hidden \
    -Isrc/graphics/metal/include -I$(OUTPUT) -Isrc/graphics/svga/include -I.build/driver-protocol

$(OUTPUT)/objects/%.o: src/graphics/metal/%.m script/metal.mk script/build-metal $(OUTPUT)/toolchain
	mkdir -p $(@D)
	xcrun clang $(CFLAGS) -MMD -MP -c $< -o $@

# The headers' records against their Rust layouts, which the Rust side
# generates; nothing of it is linked.
$(OUTPUT)/abi-layout.checked: $(OUTPUT)/abi-layout.m script/metal.mk $(OUTPUT)/toolchain
	xcrun clang $(CFLAGS) -fsyntax-only -MMD -MP -MF $(OUTPUT)/abi-layout.d -MT $@ $<
	touch $@

# Only the backend's tables are exported. Hiding the Rust library lets the
# linker discard what the renderer doesn't call.
$(OUTPUT)/libthufur_render_metal.dylib: $(OBJECTS) $(OUTPUT)/abi-layout.checked target/release/libthufur_svga.a src/graphics/metal script/metal.mk
	xcrun clang -O2 -flto=thin -g0 -Wl,-S,-x,-dead_strip -mmacosx-version-min=14.0 \
	    -dynamiclib $(OBJECTS) -Wl,-load_hidden,target/release/libthufur_svga.a \
	    -framework Foundation -framework IOSurface -framework Metal -o $@

-include $(OBJECTS:.o=.d) $(OUTPUT)/abi-layout.d
