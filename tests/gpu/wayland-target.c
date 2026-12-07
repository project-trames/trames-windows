// SPDX-License-Identifier: GPL-3.0-or-later
// Native-only test capability; the product never loads this helper.
#define _GNU_SOURCE
#include <assert.h>
#include <sys/mman.h>
#include <unistd.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>
#include "xdg-shell-client-protocol.h"
struct target { struct wl_display* display;struct wl_compositor* compositor;struct xdg_wm_base* shell;struct wl_surface* surface;struct xdg_surface* xdg;struct xdg_toplevel* top;struct wl_shm* shm;struct wl_subcompositor* sub;struct wl_surface* child;struct wl_subsurface* relation;struct wl_buffer* pixels;int configured; };
static void ping(void* data,struct xdg_wm_base* shell,uint32_t serial){(void)data;xdg_wm_base_pong(shell,serial);}
static const struct xdg_wm_base_listener shell_listener={ping};
static void global(void* data,struct wl_registry* registry,uint32_t name,const char* interface,uint32_t version) {
    struct target* t=data;
    if(!strcmp(interface,"wl_shm"))t->shm=wl_registry_bind(registry,name,&wl_shm_interface,1);
    if(!strcmp(interface,"wl_subcompositor"))t->sub=wl_registry_bind(registry,name,&wl_subcompositor_interface,1);
    if(!strcmp(interface,"wl_compositor"))t->compositor=wl_registry_bind(registry,name,&wl_compositor_interface,version<4?version:4);
    if(!strcmp(interface,"xdg_wm_base")){t->shell=wl_registry_bind(registry,name,&xdg_wm_base_interface,1);xdg_wm_base_add_listener(t->shell,&shell_listener,t);}
}
static void removed(void* data,struct wl_registry* registry,uint32_t name){(void)data;(void)registry;(void)name;}
static const struct wl_registry_listener registry_listener={global,removed};
static void configure(void* data,struct xdg_surface* surface,uint32_t serial){xdg_surface_ack_configure(surface,serial);((struct target*)data)->configured=1;}
static const struct xdg_surface_listener surface_listener={configure};
static void size(void* data,struct xdg_toplevel* top,int32_t width,int32_t height,struct wl_array* states){(void)data;(void)top;(void)width;(void)height;(void)states;}
static void close_window(void* data,struct xdg_toplevel* top){(void)data;(void)top;}
static const struct xdg_toplevel_listener top_listener={.configure=size,.close=close_window};
void* test_target_new(void) {
    struct target* t=calloc(1,sizeof(*t));assert(t);t->display=wl_display_connect(NULL);assert(t->display);
    struct wl_registry* registry=wl_display_get_registry(t->display);wl_registry_add_listener(registry,&registry_listener,t);assert(wl_display_roundtrip(t->display)>=0);assert(t->compositor&&t->shell);
    assert(t->shm&&t->sub);
    t->surface=wl_compositor_create_surface(t->compositor);
    t->child=wl_compositor_create_surface(t->compositor);t->relation=wl_subcompositor_get_subsurface(t->sub,t->child,t->surface);
    wl_subsurface_set_position(t->relation,40,50);
    int fd=memfd_create("mixed-gpu-shm",MFD_CLOEXEC);assert(fd>=0);size_t length=64*128*4;assert(!ftruncate(fd,length));
    uint32_t* map=mmap(NULL,length,PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);assert(map!=MAP_FAILED);
    for(unsigned y=0;y<128;y++)for(unsigned x=0;x<64;x++)map[y*64+x]=x<32?0x80800000:0x80000080;
    struct wl_shm_pool* pool=wl_shm_create_pool(t->shm,fd,length);t->pixels=wl_shm_pool_create_buffer(pool,0,64,128,64*4,WL_SHM_FORMAT_ARGB8888);
    wl_surface_set_buffer_transform(t->child,WL_OUTPUT_TRANSFORM_90);wl_surface_set_buffer_scale(t->child,2);
    wl_surface_attach(t->child,t->pixels,0,0);wl_surface_commit(t->child);wl_shm_pool_destroy(pool);munmap(map,length);close(fd);
    t->xdg=xdg_wm_base_get_xdg_surface(t->shell,t->surface);xdg_surface_add_listener(t->xdg,&surface_listener,t);
    t->top=xdg_surface_get_toplevel(t->xdg);xdg_toplevel_add_listener(t->top,&top_listener,t);xdg_toplevel_set_title(t->top,"Trames GPU mixed scene");xdg_surface_set_window_geometry(t->xdg,0,0,320,240);wl_surface_commit(t->surface);
    while(!t->configured)assert(wl_display_dispatch(t->display)>=0);
    wl_registry_destroy(registry);return t;
}
void* test_target_display(void* value){return ((struct target*)value)->display;}
void* test_target_surface(void* value){return ((struct target*)value)->surface;}
void test_target_free(void* value){struct target* t=value;wl_subsurface_destroy(t->relation);wl_surface_destroy(t->child);wl_buffer_destroy(t->pixels);wl_subcompositor_destroy(t->sub);wl_shm_destroy(t->shm);xdg_toplevel_destroy(t->top);xdg_surface_destroy(t->xdg);wl_surface_destroy(t->surface);xdg_wm_base_destroy(t->shell);wl_compositor_destroy(t->compositor);wl_display_flush(t->display);wl_display_disconnect(t->display);free(t);}

void test_target_pump(void* value) { struct target* t=value;assert(wl_display_roundtrip(t->display)>=0); }
