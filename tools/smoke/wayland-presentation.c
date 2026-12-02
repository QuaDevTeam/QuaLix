// Measure actual wp_presentation feedback on an isolated Weston virtual display.
// This SDR test client presents opaque QLX frames using shared-memory buffers.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include "fullscreen-shell.h"
#include "presentation.h"
#include "qualix.h"

static struct wl_display *display;
static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct zwp_fullscreen_shell_v1 *shell;
static struct wp_presentation *presentation;
static clockid_t clock_id = -1;

static void global(void *data, struct wl_registry *reg, uint32_t name, const char *iface,
                   uint32_t version) {
    (void)data;
    (void)version;
    if (!strcmp(iface, "wl_compositor"))
        compositor = wl_registry_bind(reg, name, &wl_compositor_interface, 1);
    if (!strcmp(iface, "wl_shm"))
        shm = wl_registry_bind(reg, name, &wl_shm_interface, 1);
    if (!strcmp(iface, "wp_presentation"))
        presentation = wl_registry_bind(reg, name, &wp_presentation_interface, 1);
    if (!strcmp(iface, "zwp_fullscreen_shell_v1"))
        shell = wl_registry_bind(reg, name, &zwp_fullscreen_shell_v1_interface, 1);
}
static void removed(void *data, struct wl_registry *reg, uint32_t name) {
    (void)data;
    (void)reg;
    (void)name;
}
static const struct wl_registry_listener registry_listener = {global, removed};
static void clock_info(void *data, struct wp_presentation *p, uint32_t id) {
    (void)data;
    (void)p;
    clock_id = id;
}
static const struct wp_presentation_listener presentation_listener = {clock_info};

struct buffer {
    struct wl_buffer *object;
    uint8_t *pixels;
    int busy;
};
static void release(void *data, struct wl_buffer *unused) {
    (void)unused;
    ((struct buffer *)data)->busy = 0;
}
static const struct wl_buffer_listener buffer_listener = {release};

struct feedback {
    int done;
    double time;
    uint32_t refresh, flags;
};
static void output(void *data, struct wp_presentation_feedback *p, struct wl_output *o) {
    (void)data;
    (void)p;
    (void)o;
}
static void presented(void *data, struct wp_presentation_feedback *p, uint32_t hi, uint32_t lo,
                      uint32_t ns, uint32_t refresh, uint32_t seq_hi, uint32_t seq_lo, uint32_t flags) {
    (void)p;
    (void)seq_hi;
    (void)seq_lo;
    struct feedback *f = data;
    f->done = 1;
    f->time = (double)(((uint64_t)hi << 32) | lo) + ns * 1e-9;
    f->refresh = refresh;
    f->flags = flags;
}
static void discarded(void *data, struct wp_presentation_feedback *p) {
    (void)p;
    ((struct feedback *)data)->done = 1;
}
static const struct wp_presentation_feedback_listener feedback_listener = {output, presented, discarded};

static double now(void) {
    struct timespec ts;
    if (clock_gettime(clock_id, &ts)) {
        perror("presentation clock");
        exit(2);
    }
    return ts.tv_sec + ts.tv_nsec * 1e-9;
}
static ptrdiff_t read_at(void *ctx, uint64_t offset, uint8_t *dst, size_t len) {
    ssize_t n;
    do {
        n = pread(*(int *)ctx, dst, len, (off_t)offset);
    } while (n < 0 && errno == EINTR);
    return n;
}

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: wayland-presentation opaque.qlx\n");
        return 2;
    }
    int fd = open(argv[1], O_RDONLY);
    QlxInfo info;
    QlxDecoder *clip = NULL;
    struct stat file;
    if (fd < 0 || fstat(fd, &file) ||
        qlx_open_stream(read_at, &fd, file.st_size, QLX_DEFAULT_BUDGET, NULL, 0, &clip, &info) ||
        info.color != QLX_SRGB8)
        return 2;
    display = wl_display_connect(NULL);
    if (!display)
        return 2;
    struct wl_registry *reg = wl_display_get_registry(display);
    wl_registry_add_listener(reg, &registry_listener, NULL);
    if (wl_display_roundtrip(display) < 0 || !shm || !presentation || !compositor || !shell)
        return 2;
    wp_presentation_add_listener(presentation, &presentation_listener, NULL);
    if (wl_display_roundtrip(display) < 0 || clock_id == -1)
        return 2;
    int stride = (int)info.width * 4, bytes = stride * (int)info.height;
    int mem = memfd_create("qualix-virtual-output", MFD_CLOEXEC);
    if (mem < 0 || ftruncate(mem, 2 * bytes))
        return 2;
    uint8_t *base = mmap(NULL, 2 * bytes, PROT_READ | PROT_WRITE, MAP_SHARED, mem, 0);
    if (base == MAP_FAILED)
        return 2;
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, mem, 2 * bytes);
    struct buffer buffers[2] = {0};
    for (int j = 0; j < 2; j++) {
        buffers[j].pixels = base + j * bytes;
        buffers[j].object = wl_shm_pool_create_buffer(pool, j * bytes, info.width, info.height, stride,
                                                      WL_SHM_FORMAT_XRGB8888);
        wl_buffer_add_listener(buffers[j].object, &buffer_listener, &buffers[j]);
    }
    wl_shm_pool_destroy(pool);
    close(mem);
    struct wl_surface *surface = wl_compositor_create_surface(compositor);
    zwp_fullscreen_shell_v1_present_surface(shell, surface,
                                            ZWP_FULLSCREEN_SHELL_V1_PRESENT_METHOD_DEFAULT, NULL);
    double period = (double)info.fps_den / info.fps_num, start = now();
    uint32_t received = 0, submitted = 0, refresh = 0, flags = 0;
    printf("{\"backend\":\"Weston headless Pixman, wl_shm\",\"presentation_trace\":"
           "{\"kind\":\"presentation\",\"width\":%u,\"height\":%u,\"color\":1,\"clip_frames\":%u,"
           "\"timeline_frames\":%u,\"fps_num\":%u,\"fps_den\":%u,\"events\":[",
           info.width, info.height, info.frames, info.frames, info.fps_num, info.fps_den);
    for (uint32_t ordinal = 0; ordinal < info.frames;) {
        double remaining = start + ordinal * period - now();
        if (remaining > 0) {
            struct timespec pause = {(time_t)remaining, (long)((remaining - (time_t)remaining) * 1e9)};
            while (nanosleep(&pause, &pause) && errno == EINTR) {
            }
        }
        uint64_t due = (uint64_t)((now() - start) / period);
        if (due > ordinal)
            ordinal = due >= info.frames ? info.frames - 1 : (uint32_t)due;
        struct buffer *b = &buffers[submitted % 2];
        while (b->busy)
            if (wl_display_dispatch(display) < 0)
                return 2;
        QlxFrame f;
        if (qlx_decode(clip, ordinal, &f))
            return 2;
        for (size_t k = 0; k < f.length; k += 4) {
            if (f.pixels[k + 3] != 255) {
                fprintf(stderr, "opaque source required\n");
                return 2;
            }
            b->pixels[k] = f.pixels[k + 2];
            b->pixels[k + 1] = f.pixels[k + 1];
            b->pixels[k + 2] = f.pixels[k];
            b->pixels[k + 3] = 255;
        }
        struct feedback fback = {0};
        struct wp_presentation_feedback *p = wp_presentation_feedback(presentation, surface);
        wp_presentation_feedback_add_listener(p, &feedback_listener, &fback);
        b->busy = 1;
        wl_surface_attach(surface, b->object, 0, 0);
        wl_surface_damage(surface, 0, 0, info.width, info.height);
        wl_surface_commit(surface);
        while (!fback.done)
            if (wl_display_dispatch(display) < 0)
                return 2;
        wp_presentation_feedback_destroy(p);
        ++submitted;
        if (fback.time > 0) {
            printf("%s[%.9f,%u]", received ? "," : "", fback.time - start, ordinal);
            ++received;
            refresh = fback.refresh;
            flags = fback.flags;
        }
        ++ordinal;
    }
    printf("]},\"submitted\":%u,\"present_callbacks\":%u,\"reported_refresh_ns\":%u,"
           "\"last_feedback_flags\":%u}\n",
           submitted, received, refresh, flags);
    qlx_close(clip);
    close(fd);
    wl_surface_destroy(surface);
    for (int i = 0; i < 2; i++)
        wl_buffer_destroy(buffers[i].object);
    munmap(base, 2 * bytes);
    wl_display_disconnect(display);
    return received ? 0 : 2;
}
