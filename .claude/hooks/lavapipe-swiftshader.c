// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/*
 * Takes the place of Chromium's bundled libvk_swiftshader.so so that WebGPU
 * renders with Mesa's lavapipe, which draws the visualizer many times faster
 * on a CPU. cloud-session-start.sh builds it and keeps SwiftShader next to it
 * as libvk_swiftshader_original.so.
 *
 * Chromium prefers its bundled SwiftShader over any installed CPU driver, so
 * lavapipe has to be reached through that file. Chromium also refuses a CPU
 * adapter that cannot share textures with the page, as in a container without
 * /dev/udmabuf, unless its device IDs are SwiftShader's. It then copies the
 * canvas through memory instead. So this library also reports those IDs. The
 * device name stays lavapipe's own, which is how the @gpu gate recognizes it.
 *
 * Dawn, Chromium's WebGPU library, calls vkGetInstanceProcAddr directly. ANGLE,
 * its WebGL library, goes through the Vulkan loader and the vk_icd functions,
 * which still lead to SwiftShader, so WebGL without extra switches is unchanged.
 */

#include <dlfcn.h>
#include <string.h>

#include <vulkan/vk_icd.h>
#include <vulkan/vulkan.h>

#define EXPORT __attribute__((visibility("default"))) VKAPI_ATTR

/* The IDs Chromium's gl::IsSwiftShaderDevice() looks for. */
static const uint32_t SWIFTSHADER_VENDOR_ID = 0x1AE0;
static const uint32_t SWIFTSHADER_DEVICE_ID = 0xC0DE;

static PFN_vkGetInstanceProcAddr lavapipe_get_proc;
static PFN_vkGetPhysicalDeviceProperties lavapipe_properties;
static PFN_vkGetPhysicalDeviceProperties2 lavapipe_properties2;

static PFN_vkGetInstanceProcAddr swiftshader_get_proc;
static PFN_GetPhysicalDeviceProcAddr swiftshader_get_device_proc;
static PFN_vkNegotiateLoaderICDInterfaceVersion swiftshader_negotiate;

/*
 * Loads both drivers when Chromium loads this library, which is before the GPU
 * process enters its sandbox. The build sets a run path of $ORIGIN, so the
 * original SwiftShader is found in this library's folder.
 */
__attribute__((constructor)) static void load_drivers(void) {
  void *lavapipe = dlopen("libvulkan_lvp.so", RTLD_NOW | RTLD_LOCAL);
  if (lavapipe)
    lavapipe_get_proc =
        (PFN_vkGetInstanceProcAddr)dlsym(lavapipe, "vk_icdGetInstanceProcAddr");
  void *swiftshader =
      dlopen("libvk_swiftshader_original.so", RTLD_NOW | RTLD_LOCAL);
  if (!swiftshader) return;
  swiftshader_get_proc =
      (PFN_vkGetInstanceProcAddr)dlsym(swiftshader, "vk_icdGetInstanceProcAddr");
  swiftshader_get_device_proc = (PFN_GetPhysicalDeviceProcAddr)dlsym(
      swiftshader, "vk_icdGetPhysicalDeviceProcAddr");
  swiftshader_negotiate = (PFN_vkNegotiateLoaderICDInterfaceVersion)dlsym(
      swiftshader, "vk_icdNegotiateLoaderICDInterfaceVersion");
}

/* Replaces lavapipe's vendor and device IDs with SwiftShader's. */
static void report_swiftshader_ids(VkPhysicalDeviceProperties *properties) {
  properties->vendorID = SWIFTSHADER_VENDOR_ID;
  properties->deviceID = SWIFTSHADER_DEVICE_ID;
}

/* vkGetPhysicalDeviceProperties for lavapipe with SwiftShader's device IDs. */
static VKAPI_ATTR void VKAPI_CALL get_properties(
    VkPhysicalDevice device, VkPhysicalDeviceProperties *properties) {
  lavapipe_properties(device, properties);
  report_swiftshader_ids(properties);
}

/* vkGetPhysicalDeviceProperties2 for lavapipe with SwiftShader's device IDs. */
static VKAPI_ATTR void VKAPI_CALL get_properties2(
    VkPhysicalDevice device, VkPhysicalDeviceProperties2 *properties) {
  lavapipe_properties2(device, properties);
  report_swiftshader_ids(&properties->properties);
}

/*
 * Entry point for Dawn. Returns lavapipe's functions, with its device property
 * queries swapped for the versions above. When lavapipe can't load, WebGPU gets
 * no driver at all, so the visualizer uses WebGL instead of slower SwiftShader.
 */
EXPORT PFN_vkVoidFunction VKAPI_CALL
vkGetInstanceProcAddr(VkInstance instance, const char *name) {
  if (!strcmp(name, "vkGetInstanceProcAddr"))
    return (PFN_vkVoidFunction)vkGetInstanceProcAddr;
  if (!lavapipe_get_proc) return NULL;
  PFN_vkVoidFunction function = lavapipe_get_proc(instance, name);
  if (!function) return NULL;
  if (!strcmp(name, "vkGetPhysicalDeviceProperties")) {
    lavapipe_properties = (PFN_vkGetPhysicalDeviceProperties)function;
    return (PFN_vkVoidFunction)get_properties;
  }
  if (!strcmp(name, "vkGetPhysicalDeviceProperties2") ||
      !strcmp(name, "vkGetPhysicalDeviceProperties2KHR")) {
    lavapipe_properties2 = (PFN_vkGetPhysicalDeviceProperties2)function;
    return (PFN_vkVoidFunction)get_properties2;
  }
  return function;
}

/* Forwards the Vulkan loader's instance function lookups to SwiftShader. */
EXPORT PFN_vkVoidFunction VKAPI_CALL
vk_icdGetInstanceProcAddr(VkInstance instance, const char *name) {
  return swiftshader_get_proc ? swiftshader_get_proc(instance, name) : NULL;
}

/* Forwards the Vulkan loader's device function lookups to SwiftShader. */
EXPORT PFN_vkVoidFunction VKAPI_CALL
vk_icdGetPhysicalDeviceProcAddr(VkInstance instance, const char *name) {
  return swiftshader_get_device_proc
             ? swiftshader_get_device_proc(instance, name)
             : NULL;
}

/* Agrees on SwiftShader's driver interface version with the Vulkan loader. */
EXPORT VkResult VKAPI_CALL
vk_icdNegotiateLoaderICDInterfaceVersion(uint32_t *version) {
  return swiftshader_negotiate ? swiftshader_negotiate(version)
                               : VK_ERROR_INCOMPATIBLE_DRIVER;
}
