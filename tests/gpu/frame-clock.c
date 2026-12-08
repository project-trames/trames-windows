// SPDX-License-Identifier: GPL-3.0-or-later
#define _GNU_SOURCE
#include <wayland-client.h>
#include <sys/mman.h>
#include <unistd.h>
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "xdg-shell-client-protocol.h"

struct app {
    struct wl_display *display;
    struct wl_compositor *compositor;
    struct wl_shm *shm;
    struct xdg_wm_base *wm;
    struct wl_surface *surface;
    struct wl_buffer *buffers[2];
    int configured, count, failed;
    uint32_t previous;
};

static void ping(void *data, struct xdg_wm_base *wm, uint32_t serial) {
    (void)data;
    xdg_wm_base_pong(wm, serial);
}
static const struct xdg_wm_base_listener wm_listener = {ping};

static void global(void *data, struct wl_registry *registry, uint32_t id,
                   const char *name, uint32_t version) {
    (void)version;
    struct app *app = data;
    if (!strcmp(name, "wl_compositor"))
        app->compositor = wl_registry_bind(registry, id, &wl_compositor_interface, 1);
    if (!strcmp(name, "wl_shm"))
        app->shm = wl_registry_bind(registry, id, &wl_shm_interface, 1);
    if (!strcmp(name, "xdg_wm_base")) {
        app->wm = wl_registry_bind(registry, id, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(app->wm, &wm_listener, app);
    }
}
static void removed(void *data, struct wl_registry *registry, uint32_t id) {
    (void)data;
    (void)registry;
    (void)id;
}
static const struct wl_registry_listener registry_listener = {global, removed};

static void configure(void *data, struct xdg_surface *surface, uint32_t serial) {
    xdg_surface_ack_configure(surface, serial);
    ((struct app *)data)->configured = 1;
}
static const struct xdg_surface_listener surface_listener = {configure};

static void size(void *data, struct xdg_toplevel *toplevel, int32_t width,
                 int32_t height, struct wl_array *states) {
    (void)data;
    (void)toplevel;
    (void)width;
    (void)height;
    (void)states;
}
static void close_window(void *data, struct xdg_toplevel *toplevel) {
    (void)toplevel;
    ((struct app *)data)->failed = 1;
}
static const struct xdg_toplevel_listener toplevel_listener = {
    .configure = size, .close = close_window,
};

static void draw(struct app *app);
static void done(void *data, struct wl_callback *callback, uint32_t stamp) {
    struct app *app = data;
    wl_callback_destroy(callback);
    printf("frame=%d milliseconds=%u\n", app->count, stamp);
    // The 30 ms delay makes equal timestamps a failure; allow normal u32 wrap.
    if (app->count && ((int32_t)(stamp - app->previous) <= 0)) {
        app->failed = 1;
        return;
    }
    app->previous = stamp;
    app->count++;
    if (app->count < 8) {
        usleep(30000);
        draw(app);
    }
}
static const struct wl_callback_listener frame_listener = {done};

static void draw(struct app *app) {
    struct wl_callback *callback = wl_surface_frame(app->surface);
    wl_callback_add_listener(callback, &frame_listener, app);
    wl_surface_attach(app->surface, app->buffers[app->count % 2], 0, 0);
    wl_surface_damage(app->surface, 0, 0, 32, 32);
    wl_surface_commit(app->surface);
}

int main(void) {
    setbuf(stdout, NULL);
    struct app app = {0};
    app.display = wl_display_connect(NULL);
    assert(app.display);
    struct wl_registry *registry = wl_display_get_registry(app.display);
    wl_registry_add_listener(registry, &registry_listener, &app);
    assert(wl_display_roundtrip(app.display) >= 0);
    assert(app.compositor && app.shm && app.wm);
    app.surface = wl_compositor_create_surface(app.compositor);
    struct xdg_surface *surface = xdg_wm_base_get_xdg_surface(app.wm, app.surface);
    xdg_surface_add_listener(surface, &surface_listener, &app);
    struct xdg_toplevel *toplevel = xdg_surface_get_toplevel(surface);
    xdg_toplevel_add_listener(toplevel, &toplevel_listener, &app);
    xdg_toplevel_set_title(toplevel, "Trames frame clock regression");
    wl_surface_commit(app.surface);
    while (!app.configured)
        assert(wl_display_dispatch(app.display) >= 0);

    int fd = memfd_create("frame-clock", MFD_CLOEXEC);
    assert(fd >= 0 && !ftruncate(fd, 8192));
    uint32_t *map = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    assert(map != MAP_FAILED);
    for (int i = 0; i < 2048; i++)
        map[i] = i < 1024 ? 0xff285caa : 0xff36c98f;
    struct wl_shm_pool *pool = wl_shm_create_pool(app.shm, fd, 8192);
    for (int i = 0; i < 2; i++)
        app.buffers[i] = wl_shm_pool_create_buffer(pool, i * 4096, 32, 32, 128,
                                                  WL_SHM_FORMAT_ARGB8888);
    wl_shm_pool_destroy(pool);
    close(fd);
    draw(&app);
    while (!app.failed && app.count < 8)
        assert(wl_display_dispatch(app.display) >= 0);
    wl_display_disconnect(app.display);
    printf("FRAME_CLOCK_%s callbacks=%d\n", app.failed ? "FAILED" : "PASS", app.count);
    return app.failed || app.count != 8;
}
