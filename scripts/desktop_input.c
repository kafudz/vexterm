/*
 * Test-only Wayland input helper for scripts/desktop_compat.py.
 *
 * Uses the wlroots virtual-keyboard and virtual-pointer protocols (the same
 * ones wtype uses for keys) to send a caller-selected XKB layout or raw
 * pointer motion/buttons to a headless compositor. Not linked into vexterm.
 *
 * Usage:
 *   desktop-input keyboard <layout> <hold_ms> [keycode ...]
 *   desktop-input pointer <x_extent> <y_extent> <op>...
 *     op = move:X:Y | down:BUTTON | up:BUTTON | sleep:MS
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>

#include "vk-protocol.h"
#include "vp-protocol.h"

struct state {
    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_seat *seat;
    struct zwp_virtual_keyboard_manager_v1 *keyboard_manager;
    struct zwlr_virtual_pointer_manager_v1 *pointer_manager;
};

static uint32_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint32_t)(ts.tv_sec * 1000u + ts.tv_nsec / 1000000u);
}

static void registry_global(void *data, struct wl_registry *registry, uint32_t name,
                            const char *interface, uint32_t version) {
    struct state *state = data;
    if (strcmp(interface, wl_seat_interface.name) == 0 && !state->seat) {
        state->seat = wl_registry_bind(registry, name, &wl_seat_interface, version < 1 ? version : 1);
    } else if (strcmp(interface, zwp_virtual_keyboard_manager_v1_interface.name) == 0) {
        state->keyboard_manager = wl_registry_bind(
            registry, name, &zwp_virtual_keyboard_manager_v1_interface,
            version < 1 ? version : 1);
    } else if (strcmp(interface, zwlr_virtual_pointer_manager_v1_interface.name) == 0) {
        state->pointer_manager = wl_registry_bind(
            registry, name, &zwlr_virtual_pointer_manager_v1_interface,
            version < 1 ? version : 1);
    }
}

static void registry_global_remove(void *data, struct wl_registry *registry, uint32_t name) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener registry_listener = {
    .global = registry_global,
    .global_remove = registry_global_remove,
};

static int connect_state(struct state *state) {
    memset(state, 0, sizeof(*state));
    state->display = wl_display_connect(NULL);
    if (!state->display) {
        fprintf(stderr, "desktop-input: cannot connect to WAYLAND_DISPLAY\n");
        return -1;
    }
    state->registry = wl_display_get_registry(state->display);
    wl_registry_add_listener(state->registry, &registry_listener, state);
    if (wl_display_roundtrip(state->display) < 0) {
        fprintf(stderr, "desktop-input: registry roundtrip failed\n");
        return -1;
    }
    return 0;
}

static void disconnect_state(struct state *state) {
    if (state->keyboard_manager) {
        zwp_virtual_keyboard_manager_v1_destroy(state->keyboard_manager);
    }
    if (state->pointer_manager) {
        zwlr_virtual_pointer_manager_v1_destroy(state->pointer_manager);
    }
    if (state->seat) {
        wl_seat_destroy(state->seat);
    }
    if (state->registry) {
        wl_registry_destroy(state->registry);
    }
    if (state->display) {
        wl_display_flush(state->display);
        wl_display_disconnect(state->display);
    }
}

static int write_all(int fd, const char *data, size_t size) {
    while (size > 0) {
        ssize_t written = write(fd, data, size);
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        data += written;
        size -= (size_t)written;
    }
    return 0;
}

static int run_keyboard(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: keyboard <layout> <hold_ms> [keycode ...]\n");
        return 2;
    }
    const char *layout = argv[0];
    long hold_ms = strtol(argv[1], NULL, 10);
    if (hold_ms < 0) {
        hold_ms = 0;
    }
    struct state state;
    if (connect_state(&state) < 0) {
        return 1;
    }
    if (!state.seat || !state.keyboard_manager) {
        fprintf(stderr, "desktop-input: compositor lacks seat or virtual-keyboard manager\n");
        disconnect_state(&state);
        return 1;
    }
    struct zwp_virtual_keyboard_v1 *keyboard =
        zwp_virtual_keyboard_manager_v1_create_virtual_keyboard(state.keyboard_manager, state.seat);

    struct xkb_context *ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    if (!ctx) {
        fprintf(stderr, "desktop-input: xkb_context_new failed\n");
        disconnect_state(&state);
        return 1;
    }
    struct xkb_rule_names names = {
        .rules = "evdev",
        .model = "pc105",
        .layout = layout,
        .variant = NULL,
        .options = NULL,
    };
    struct xkb_keymap *keymap = xkb_keymap_new_from_names(ctx, &names, XKB_KEYMAP_COMPILE_NO_FLAGS);
    if (!keymap) {
        fprintf(stderr, "desktop-input: cannot compile XKB layout %s\n", layout);
        xkb_context_unref(ctx);
        disconnect_state(&state);
        return 1;
    }
    char *text = xkb_keymap_get_as_string(keymap, XKB_KEYMAP_FORMAT_TEXT_V1);
    if (!text) {
        fprintf(stderr, "desktop-input: cannot serialize keymap\n");
        xkb_keymap_unref(keymap);
        xkb_context_unref(ctx);
        disconnect_state(&state);
        return 1;
    }
    size_t size = strlen(text) + 1;
    int fd = memfd_create("vexterm-test-keymap", MFD_CLOEXEC);
    if (fd < 0) {
        char path[] = "/tmp/vexterm-test-keymap-XXXXXX";
        fd = mkstemp(path);
        if (fd >= 0) {
            unlink(path);
        }
    }
    if (fd < 0 || ftruncate(fd, (off_t)size) != 0 || write_all(fd, text, size) != 0 ||
        lseek(fd, 0, SEEK_SET) < 0) {
        fprintf(stderr, "desktop-input: cannot stage keymap fd\n");
        if (fd >= 0) {
            close(fd);
        }
        free(text);
        xkb_keymap_unref(keymap);
        xkb_context_unref(ctx);
        disconnect_state(&state);
        return 1;
    }
    free(text);
    xkb_keymap_unref(keymap);
    xkb_context_unref(ctx);

    zwp_virtual_keyboard_v1_keymap(keyboard, WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1, fd, (uint32_t)size);
    close(fd);
    wl_display_roundtrip(state.display);
    usleep(100000);

    for (int i = 2; i < argc; i++) {
        char *end = NULL;
        long code = strtol(argv[i], &end, 10);
        if (!end || *end != '\0' || code <= 0 || code > 511) {
            fprintf(stderr, "desktop-input: invalid keycode %s\n", argv[i]);
            continue;
        }
        zwp_virtual_keyboard_v1_key(keyboard, now_ms(), (uint32_t)code,
                                    WL_KEYBOARD_KEY_STATE_PRESSED);
        wl_display_flush(state.display);
        usleep(40000);
        zwp_virtual_keyboard_v1_key(keyboard, now_ms(), (uint32_t)code,
                                    WL_KEYBOARD_KEY_STATE_RELEASED);
        wl_display_flush(state.display);
        usleep(50000);
    }
    if (hold_ms > 0) {
        usleep((useconds_t)hold_ms * 1000u);
    }
    wl_display_roundtrip(state.display);
    zwp_virtual_keyboard_v1_destroy(keyboard);
    disconnect_state(&state);
    return 0;
}

static int run_pointer(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: pointer <x_extent> <y_extent> <op>...\n");
        return 2;
    }
    long x_extent = strtol(argv[0], NULL, 10);
    long y_extent = strtol(argv[1], NULL, 10);
    if (x_extent <= 0 || y_extent <= 0) {
        fprintf(stderr, "desktop-input: invalid extents\n");
        return 2;
    }
    struct state state;
    if (connect_state(&state) < 0) {
        return 1;
    }
    if (!state.seat || !state.pointer_manager) {
        fprintf(stderr, "desktop-input: compositor lacks seat or virtual-pointer manager\n");
        disconnect_state(&state);
        return 1;
    }
    struct zwlr_virtual_pointer_v1 *pointer =
        zwlr_virtual_pointer_manager_v1_create_virtual_pointer(state.pointer_manager, state.seat);
    wl_display_roundtrip(state.display);
    for (int i = 2; i < argc; i++) {
        const char *op = argv[i];
        if (strncmp(op, "move:", 5) == 0) {
            long x = 0, y = 0;
            if (sscanf(op + 5, "%ld:%ld", &x, &y) != 2 || x < 0 || y < 0 ||
                x > x_extent || y > y_extent) {
                fprintf(stderr, "desktop-input: bad move op %s\n", op);
                continue;
            }
            zwlr_virtual_pointer_v1_motion_absolute(
                pointer, now_ms(), (uint32_t)x, (uint32_t)y, (uint32_t)x_extent,
                (uint32_t)y_extent);
            zwlr_virtual_pointer_v1_frame(pointer);
            wl_display_flush(state.display);
            usleep(60000);
        } else if (strncmp(op, "down:", 5) == 0 || strncmp(op, "up:", 3) == 0) {
            long button = strtol(op + (op[0] == 'd' ? 5 : 3), NULL, 10);
            if (button <= 0) {
                fprintf(stderr, "desktop-input: bad button op %s\n", op);
                continue;
            }
            zwlr_virtual_pointer_v1_button(
                pointer, now_ms(), (uint32_t)button,
                op[0] == 'd' ? WL_POINTER_BUTTON_STATE_PRESSED : WL_POINTER_BUTTON_STATE_RELEASED);
            zwlr_virtual_pointer_v1_frame(pointer);
            wl_display_flush(state.display);
            usleep(60000);
        } else if (strncmp(op, "sleep:", 6) == 0) {
            long ms = strtol(op + 6, NULL, 10);
            if (ms > 0) {
                usleep((useconds_t)ms * 1000u);
            }
        } else {
            fprintf(stderr, "desktop-input: unknown pointer op %s\n", op);
        }
    }
    wl_display_roundtrip(state.display);
    zwlr_virtual_pointer_v1_destroy(pointer);
    disconnect_state(&state);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: desktop-input keyboard|pointer ...\n");
        return 2;
    }
    if (strcmp(argv[1], "keyboard") == 0) {
        return run_keyboard(argc - 2, argv + 2);
    }
    if (strcmp(argv[1], "pointer") == 0) {
        return run_pointer(argc - 2, argv + 2);
    }
    fprintf(stderr, "desktop-input: unknown mode %s\n", argv[1]);
    return 2;
}
