#ifndef THUFUR_METAL_COMPLETION_H
#define THUFUR_METAL_COMPLETION_H
#include "internal.h"

/* Leave command-buffer credit for sealing both admitted packets. Metal's
 * default queue can otherwise block allocation before our backpressure. */
enum { COPY_PENDING_LIMIT = 32, COPY_CPU_FILL_BYTES = 1 << 20 };
@interface MetalNode : NSObject
@property(nonatomic, weak) MetalContext *owner;
@property(nonatomic, strong) id<MTLSharedEvent> event;
@property(nonatomic, strong) id<MTLCommandQueue> queue;
@property(nonatomic, strong) id<MTLComputePipelineState> fill;
@property(nonatomic, strong) id<MTLComputePipelineState> write;
@property(nonatomic, strong) id<MTLFence> fence;
@property(nonatomic, strong) id<MTLBuffer> scratch;
@property(nonatomic, strong) NSMutableData *pixels;
@property(nonatomic) dispatch_queue_t readQueue;
@property(nonatomic, strong) MetalReadback *readback;
@property(nonatomic, strong) MetalResident *readResident;
@property(nonatomic, strong) MetalSubmission *current;
@property(nonatomic, strong) NSMutableArray<id<MTLCommandBuffer>> *commands;
@property(nonatomic) uint32_t engine;
@property(nonatomic) uint64_t last;
@property(nonatomic) BOOL encoded;
@property(nonatomic, strong) id<MTLBuffer> fillTarget;
@property(nonatomic, strong) id<MTLCommandBuffer> fillUpload;
@property(nonatomic) NSUInteger fillCount;
@property(nonatomic) uint64_t fillEnd;
@end

void copy_commit(MetalNode *, id<MTLCommandBuffer>);
void copy_retire(MetalNode *);
BOOL copy_pipelines(MetalNode *, id<MTLDevice>);
int copy_flush(MetalNode *);
int copy_segment(void *, void *, id<MTLBuffer>, uint64_t, uint64_t, uint64_t);
int fill_segment(void *, void *, id<MTLBuffer>, uint64_t, uint64_t, uint32_t);
int copy_poll(void *, void *);
void *copy_read_buffer(void *, void *, size_t);
int copy_read_begin(void *, void *, uint32_t, uint32_t, uint32_t,
                    const ThufurTransferPlan *, uint32_t, void *, size_t);
int copy_read_poll(void *, void *);
int copy_filled(void *, void *, uint64_t *);
#endif
