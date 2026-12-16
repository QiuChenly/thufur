#include "internal.h"
#include <CommonCrypto/CommonDigest.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>

/* New pipelines append fixed-size segments; existing files are never
 * rewritten. The newest segments within the byte bound are loaded. */
#define SEGMENT_ENTRIES 32
#define CACHE_BYTES (1024ULL * 1024 * 1024)
/* The entry points that sources drew with in an earlier process, each a
 * truncated digest of its source and the entry's key. */
#define DRAWN_FILE "drawn-entries"
#define DRAWN_DIGEST 16
#define DRAWN_BYTES 64
#define DRAWN_ENTRIES 65536

@interface MetalPipelineCache : NSObject
@property(nonatomic, strong) id<MTLDevice> device;
@property(nonatomic, strong) NSArray<id<MTLBinaryArchive>> *loaded;
@property(nonatomic, strong) id<MTLBinaryArchive> building;
@property(nonatomic, strong) NSURL *directory;
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, strong)
    NSMutableDictionary<NSData *, NSMutableArray<NSString *> *> *drawn;
@property(nonatomic) unsigned drawnCount;
/* How many sources drew with each entry point, variant and constants. */
@property(nonatomic, strong) NSCountedSet<NSString *> *usual;
@property(nonatomic) unsigned dirty;
@property(nonatomic) BOOL profile;
@end
@implementation MetalPipelineCache
@end

static id<MTLBinaryArchive> archive(id<MTLDevice> device, NSURL *url)
{
    MTLBinaryArchiveDescriptor *descriptor = [MTLBinaryArchiveDescriptor new];
    descriptor.url = url;
    return [device newBinaryArchiveWithDescriptor:descriptor error:NULL];
}

/* Newest segments first, keeping CACHE_BYTES; older or unreadable files go.
 * A cache is disposable: concurrent processes may lose entries, never state. */
static NSArray<id<MTLBinaryArchive>> *trim(MetalPipelineCache *cache, BOOL load)
{
    NSFileManager *files = NSFileManager.defaultManager;
    NSArray<NSURLResourceKey> *keys =
        @[ NSURLContentModificationDateKey, NSURLFileSizeKey ];
    NSMutableArray<NSURL *> *segments = [NSMutableArray array];
    for (NSURL *url in [files contentsOfDirectoryAtURL:cache.directory
                            includingPropertiesForKeys:keys
                                               options:0
                                                 error:NULL]) {
        if ([url.pathExtension isEqualToString:@"metalarc"]) {
            [segments addObject:url];
        }
    }
    [segments sortUsingComparator:^NSComparisonResult(NSURL *a, NSURL *b) {
      NSDate *x = nil, *y = nil;
      [a getResourceValue:&x forKey:NSURLContentModificationDateKey error:NULL];
      [b getResourceValue:&y forKey:NSURLContentModificationDateKey error:NULL];
      return [y compare:x];
    }];
    NSMutableArray<id<MTLBinaryArchive>> *loaded = [NSMutableArray array];
    uint64_t total = 0;
    for (NSURL *url in segments) {
        NSNumber *size = nil;
        [url getResourceValue:&size forKey:NSURLFileSizeKey error:NULL];
        id<MTLBinaryArchive> segment = nil;
        if (total + size.unsignedLongLongValue <= CACHE_BYTES &&
            (!load || (segment = archive(cache.device, url)))) {
            total += size.unsignedLongLongValue;
            if (segment) {
                [loaded addObject:segment];
            }
            continue;
        }
        [files removeItemAtURL:url error:NULL];
    }
    return loaded;
}

static void save(MetalPipelineCache *cache)
{
    if (!cache.dirty) {
        return;
    }
    NSString *name = NSUUID.UUID.UUIDString;
    NSURL *temporary = [cache.directory
        URLByAppendingPathComponent:[name stringByAppendingString:@".tmp"]];
    NSError *error = nil;
    if ([cache.building serializeToURL:temporary error:&error] &&
        rename(temporary.fileSystemRepresentation,
               [cache.directory URLByAppendingPathComponent:
                                    [name stringByAppendingString:@".metalarc"]]
                   .fileSystemRepresentation)) {
        error = [NSError errorWithDomain:NSPOSIXErrorDomain
                                    code:errno
                                userInfo:nil];
    }
    [NSFileManager.defaultManager removeItemAtURL:temporary error:NULL];
    if (error) {
        metal_report(THUFUR_REPORT_WARNING, error.description.UTF8String,
                     "Saving the pipeline cache failed");
    }
    cache.dirty = 0;
    cache.building = archive(cache.device, nil);
    trim(cache, NO);
}

void pipeline_cache_open(MetalContext *r)
{
    const char *override = getenv("THUFUR_METAL_CACHE_DIR");
    if (override && !*override) {
        return;
    }
    NSFileManager *files = NSFileManager.defaultManager;
    NSURL *base = override
                      ? [NSURL fileURLWithPath:@(override) isDirectory:YES]
                      : [[files URLsForDirectory:NSCachesDirectory
                                       inDomains:NSUserDomainMask]
                                .firstObject
                            URLByAppendingPathComponent:@"moe.zhs.thufur/Metal"
                                            isDirectory:YES];
    NSOperatingSystemVersion os =
        NSProcessInfo.processInfo.operatingSystemVersion;
    NSURL *directory = [base
        URLByAppendingPathComponent:[NSString
                                        stringWithFormat:@"v3-%llx-%ld.%ld.%ld",
                                                         r->device.registryID,
                                                         (long)os.majorVersion,
                                                         (long)os.minorVersion,
                                                         (long)os.patchVersion]
                        isDirectory:YES];
    if (!base || ![files createDirectoryAtURL:directory
                     withIntermediateDirectories:YES
                                      attributes:nil
                                           error:NULL]) {
        return;
    }
    /* Whatever another device, system or format left is never read again. */
    for (NSURL *url in [files contentsOfDirectoryAtURL:base
                            includingPropertiesForKeys:nil
                                               options:0
                                                 error:NULL]) {
        if (![url.lastPathComponent
                isEqualToString:directory.lastPathComponent]) {
            [files removeItemAtURL:url error:NULL];
        }
    }
    MetalPipelineCache *cache = [MetalPipelineCache new];
    cache.device = r->device;
    cache.directory = directory;
    cache.profile = r->profile;
    cache.queue = dispatch_queue_create("moe.zhs.thufur.metal-cache",
                                        DISPATCH_QUEUE_SERIAL);
    cache.loaded = trim(cache, YES);
    cache.building = archive(r->device, nil);
    cache.drawn = [NSMutableDictionary dictionary];
    cache.usual = [NSCountedSet set];
    NSData *drawn = [NSData
        dataWithContentsOfURL:[directory
                                  URLByAppendingPathComponent:@DRAWN_FILE]];
    for (NSUInteger at = 0; at + DRAWN_BYTES <= drawn.length;
         at += DRAWN_BYTES) {
        const char *record = (const char *)drawn.bytes + at;
        NSString *entry =
            [[NSString alloc] initWithBytes:record + DRAWN_DIGEST
                                     length:strnlen(record + DRAWN_DIGEST,
                                                    DRAWN_BYTES - DRAWN_DIGEST)
                                   encoding:NSUTF8StringEncoding];
        if (entry.length) {
            NSData *digest = [NSData dataWithBytes:record length:DRAWN_DIGEST];
            NSMutableArray<NSString *> *entries = cache.drawn[digest];
            if (!entries) {
                cache.drawn[digest] = entries = [NSMutableArray array];
            }
            if (![entries containsObject:entry]) {
                [entries addObject:entry];
                [cache.usual addObject:entry];
                cache.drawnCount++;
            }
        }
    }
    if (cache.building) {
        r->pipelineCache = cache;
    }
}

static NSData *source_digest(NSString *source)
{
    NSData *text = [source dataUsingEncoding:NSUTF8StringEncoding];
    unsigned char digest[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(text.bytes, (CC_LONG)text.length, digest);
    return [NSData dataWithBytes:digest length:DRAWN_DIGEST];
}

NSArray<NSString *> *pipeline_cache_drawn(MetalContext *r, NSString *source)
{
    MetalPipelineCache *cache = r->pipelineCache;
    @synchronized(cache) {
        return cache.drawn.count ? [cache.drawn[source_digest(source)] copy]
                                 : nil;
    }
}

NSString *pipeline_cache_usual(MetalContext *r, NSString *entry)
{
    MetalPipelineCache *cache = r->pipelineCache;
    NSString *prefix = [entry stringByAppendingString:@"/"];
    NSString *best = nil;
    NSUInteger most = 0;
    @synchronized(cache) {
        for (NSString *record in cache.usual) {
            NSUInteger count = [cache.usual countForObject:record];
            if (count > most && [record hasPrefix:prefix]) {
                best = record;
                most = count;
            }
        }
    }
    return best;
}

void pipeline_cache_note_drawn(MetalContext *r, NSString *source,
                               NSString *entry)
{
    MetalPipelineCache *cache = r->pipelineCache;
    const char *name = entry.UTF8String;
    if (!cache || strlen(name) >= DRAWN_BYTES - DRAWN_DIGEST) {
        return;
    }
    NSData *digest = source_digest(source);
    /* Pipeline builds note from their own threads. */
    @synchronized(cache) {
        NSMutableArray<NSString *> *entries = cache.drawn[digest];
        if ([entries containsObject:entry]) {
            return;
        }
        if (cache.drawnCount >= DRAWN_ENTRIES) {
            return;
        }
        if (!entries) {
            cache.drawn[digest] = entries = [NSMutableArray array];
        }
        [entries addObject:entry];
        [cache.usual addObject:entry];
        cache.drawnCount++;
    }
    NSMutableData *record = [NSMutableData dataWithLength:DRAWN_BYTES];
    memcpy(record.mutableBytes, digest.bytes, DRAWN_DIGEST);
    memcpy((char *)record.mutableBytes + DRAWN_DIGEST, name, strlen(name));
    dispatch_async(cache.queue, ^{
      const char *path =
          [cache.directory URLByAppendingPathComponent:@DRAWN_FILE]
              .fileSystemRepresentation;
      int file = open(path, O_WRONLY | O_APPEND | O_CREAT, 0644);
      if (file >= 0) {
          (void)!write(file, record.bytes, record.length);
          close(file);
      }
    });
}

void pipeline_cache_close(MetalContext *r)
{
    MetalPipelineCache *cache = r->pipelineCache;
    if (cache) {
        dispatch_sync(cache.queue, ^{
          save(cache);
        });
        r->pipelineCache = nil;
    }
}

id<MTLRenderPipelineState>
render_pipeline(MetalContext *r, MTLRenderPipelineDescriptor *descriptor,
                NSError **error)
{
    MetalPipelineCache *cache = r->pipelineCache;
    id<MTLRenderPipelineState> result = nil;
    if (cache.loaded.count) {
        descriptor.binaryArchives = cache.loaded;
        result = [r->device
            newRenderPipelineStateWithDescriptor:descriptor
                                         options:
                                             MTLPipelineOptionFailOnBinaryArchiveMiss
                                      reflection:NULL
                                           error:error];
    }
    BOOL hit = result != nil;
    if (!result) {
        result = [r->device newRenderPipelineStateWithDescriptor:descriptor
                                                           error:error];
    }
    if (cache.profile) {
        fprintf(stderr, "thufur_metal archive kind=render hit=%d result=%d\n",
                hit, result != nil);
    }
    if (result && !hit && cache) {
        MTLRenderPipelineDescriptor *owned = [descriptor copy];
        owned.binaryArchives = nil;
        dispatch_async(cache.queue, ^{
          if ([cache.building addRenderPipelineFunctionsWithDescriptor:owned
                                                                 error:NULL]) {
              cache.dirty++;
              if (cache.dirty >= SEGMENT_ENTRIES) {
                  save(cache);
              }
          }
        });
    }
    return result;
}

id<MTLComputePipelineState>
compute_state(MetalContext *r, id<MTLFunction> function, NSError **error)
{
    if (!function) {
        return nil;
    }
    MetalPipelineCache *cache = r->pipelineCache;
    MTLComputePipelineDescriptor *descriptor =
        [MTLComputePipelineDescriptor new];
    descriptor.computeFunction = function;
    if (cache.loaded.count) {
        descriptor.binaryArchives = cache.loaded;
    }
    id<MTLComputePipelineState> result =
        cache.loaded.count
            ? [r->device
                  newComputePipelineStateWithDescriptor:descriptor
                                                options:
                                                    MTLPipelineOptionFailOnBinaryArchiveMiss
                                             reflection:NULL
                                                  error:error]
            : nil;
    BOOL hit = result != nil;
    if (!result) {
        result = [r->device newComputePipelineStateWithDescriptor:descriptor
                                                          options:0
                                                       reflection:NULL
                                                            error:error];
    }
    if (cache.profile) {
        fprintf(stderr, "thufur_metal archive kind=compute hit=%d result=%d\n",
                hit, result != nil);
    }
    if (result && !hit && cache) {
        descriptor.binaryArchives = nil;
        dispatch_async(cache.queue, ^{
          if ([cache.building
                  addComputePipelineFunctionsWithDescriptor:descriptor
                                                      error:NULL]) {
              cache.dirty++;
              if (cache.dirty >= SEGMENT_ENTRIES) {
                  save(cache);
              }
          }
        });
    }
    return result;
}
