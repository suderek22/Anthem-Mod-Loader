#ifndef ANTHEM_PLUGIN_H
#define ANTHEM_PLUGIN_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define ANTHEM_PLUGIN_ABI_VERSION 1

typedef const char *(*anthem_plugin_invoke_fn)(const char *request_json);

typedef struct anthem_plugin_descriptor_v1 {
    uint32_t struct_size;
    uint32_t abi_version;
    const char *id;
    const char *name;
    const char *author;
    const char *version;
    const char *repository;
    const char *description;
    anthem_plugin_invoke_fn invoke;
} anthem_plugin_descriptor_v1;

#ifdef _WIN32
#define ANTHEM_PLUGIN_EXPORT __declspec(dllexport)
#else
#define ANTHEM_PLUGIN_EXPORT
#endif

ANTHEM_PLUGIN_EXPORT const anthem_plugin_descriptor_v1 *anthem_plugin_v1(void);

#ifdef __cplusplus
}
#endif

#endif
