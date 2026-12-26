// WidgetKit's public Swift API has no Objective-C equivalent. Clang supplies the
// Swift calling convention for the metadata accessor and the implicit self argument.
// The symbol names below are exported in Apple's WidgetKit.tbd.
#include <dlfcn.h>
#include <stdint.h>
#include <stddef.h>

typedef struct { void *type; uintptr_t state; } Metadata;
typedef Metadata __attribute__((swiftcall)) (*MetadataFn)(uintptr_t);
typedef void *__attribute__((swiftcall)) (*SharedFn)(void * __attribute__((swift_context)));
typedef void __attribute__((swiftcall)) (*ReloadFn)(void * __attribute__((swift_context)));

static void reload(void *kit, const char *type, const char *shared, const char *method) {
    MetadataFn metadata = (MetadataFn)dlsym(kit, type);
    SharedFn instance = (SharedFn)dlsym(kit, shared);
    ReloadFn invoke = (ReloadFn)dlsym(kit, method);
    void (*release)(void *) = (void (*)(void *))dlsym(kit, "swift_release");
    if (!metadata || !instance || !invoke || !release) return;
    void *meta = metadata(0).type;
    void *center = meta ? instance(meta) : NULL;
    if (center) {
        invoke(center);
        release(center);
    }
}

void cloak_widgetkit_reload_all(void) {
    void *kit = dlopen("/System/Library/Frameworks/WidgetKit.framework/WidgetKit", RTLD_LAZY | RTLD_LOCAL | RTLD_NODELETE);
    if (!kit) return;
    // WidgetCenter.shared.reloadAllTimelines()
    reload(kit, "$s9WidgetKit0A6CenterCMa", "$s9WidgetKit0A6CenterC6sharedACvgZ",
           "$s9WidgetKit0A6CenterC18reloadAllTimelinesyyFTj");
    // ControlCenter.shared.reloadAllControls() is available on macOS 26 and later.
    reload(kit, "$s9WidgetKit13ControlCenterCMa", "$s9WidgetKit13ControlCenterC6sharedACvgZ",
           "$s9WidgetKit13ControlCenterC17reloadAllControlsyyFTj");
    dlclose(kit);
}
