// Optional non-windowed diagnostic. Compare two fresh processes with the same
// private target. Only the second submits an actual render pass. Not linked
// into Link. This intentionally exercises the GPU allocation under study.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <libproc.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static int record(const char *stage) {
    struct rusage_info_v4 usage = {};
    if (proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t *)&usage)) {
        return 1;
    }
    printf("%s %llu %llu %llu\n", stage, usage.ri_phys_footprint, usage.ri_lifetime_max_phys_footprint,
           usage.ri_resident_size);
    return 0;
}

int main(int argc, char *argv[]) {
    if (argc != 2 || (strcmp(argv[1], "empty") && strcmp(argv[1], "clear"))) {
        fprintf(stderr, "Expected empty or clear\n");
        return 2;
    }
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        MTLTextureDescriptor *desc =
            [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                               width:2176
                                                              height:1468
                                                           mipmapped:NO];
        desc.usage = MTLTextureUsageRenderTarget;
        desc.storageMode = MTLStorageModePrivate;
        id<MTLTexture> texture = [device newTextureWithDescriptor:desc];
        id<MTLCommandQueue> queue = [device newCommandQueue];
        id<MTLCommandBuffer> buffer = [queue commandBuffer];
        if (!texture || !buffer || record("ready"))
            return 1;
        if (!strcmp(argv[1], "clear")) {
            MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
            pass.colorAttachments[0].texture = texture;
            pass.colorAttachments[0].loadAction = MTLLoadActionClear;
            pass.colorAttachments[0].storeAction = MTLStoreActionStore;
            id<MTLRenderCommandEncoder> encoder = [buffer renderCommandEncoderWithDescriptor:pass];
            if (!encoder)
                return 1;
            [encoder endEncoding];
        }
        if (record("encoded"))
            return 1;
        [buffer commit];
        [buffer waitUntilCompleted];
        if (buffer.status != MTLCommandBufferStatusCompleted)
            return 1;
        return record("completed");
    }
}
