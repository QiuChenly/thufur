//! Pointer callbacks are serialized by WDDM, independently of DMA service.
use super::*;
use crate::protocol::cursor::Shape;

pub(in crate::bindings) unsafe extern "C" fn pointer_position(
    adapter: HANDLE,
    args: *const DXGKARG_SETPOINTERPOSITION,
) -> NTSTATUS {
    // SAFETY: WDDM retains its input and the attached runtime at PASSIVE_LEVEL.
    unsafe {
        let result = (|| {
            let args = args.as_ref().ok_or(THUFUR_INVALID)?;
            let port = runtime(adapter)?.display_port();
            if args.VidPnSourceId >= port.sources() {
                return Err(THUFUR_INVALID);
            }
            if args.Flags.__bindgen_anon_1.Value & !1 != 0 {
                return Err(THUFUR_NOT_SUPPORTED);
            }
            // Windows may hide a pointer on a source whose topology is disabled.
            if port.mode(args.VidPnSourceId)?.is_some() {
                port.cursor_position(
                    args.VidPnSourceId,
                    args.X,
                    args.Y,
                    args.Flags.__bindgen_anon_1.Value != 0,
                );
            }
            Ok(())
        })();
        result.err().unwrap_or(THUFUR_SUCCESS)
    }
}

pub(in crate::bindings) unsafe extern "C" fn pointer_shape(
    adapter: HANDLE,
    args: *const DXGKARG_SETPOINTERSHAPE,
) -> NTSTATUS {
    // SAFETY: WDDM retains this input and excludes other pointer callbacks.
    unsafe {
        let result = (|| {
            let args = args.as_ref().ok_or(THUFUR_INVALID)?;
            let runtime = runtime(adapter)?;
            let port = runtime.display_port();
            if args.VidPnSourceId >= port.sources() || args.pPixels.is_null() {
                return Err(THUFUR_INVALID);
            }
            let shape = Shape {
                width: args.Width,
                height: args.Height,
                pitch: args.Pitch,
                format: args.Flags.__bindgen_anon_1.Value,
                hot_x: args.XHot,
                hot_y: args.YHot,
            };
            let bytes = shape.source_bytes().ok_or(THUFUR_INVALID)?;
            let source = core::slice::from_raw_parts(args.pPixels.cast::<u8>(), bytes);
            let memory = &mut *runtime.display_state().cursor.get();
            shape
                .encode(source, memory.bytes_mut())
                .ok_or(THUFUR_INVALID)?;
            port.cursor_shape(memory.physical)
        })();
        result.err().unwrap_or(THUFUR_SUCCESS)
    }
}
