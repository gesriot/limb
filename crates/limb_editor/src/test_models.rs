//! Small glTF files for the tests of dropping and importing models.

use glam::Vec3;

/// A `.gltf` that keeps its triangles in `buffer`, a file beside it, and names
/// `images` without needing them. Each box, from corner to corner, is a node
/// with its own mesh and material. Returns the text and the buffer.
pub(crate) fn box_gltf(boxes: &[(Vec3, Vec3)], buffer: &str, images: &[&str]) -> (String, Vec<u8>) {
    let mut bytes = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    for (index, (min, max)) in boxes.iter().enumerate() {
        for corner in 0..8 {
            let pick = |axis: usize| {
                let end = if corner >> axis & 1 == 1 { max } else { min };
                end[axis].to_le_bytes()
            };
            bytes.extend([0, 1, 2].into_iter().flat_map(pick));
        }
        views.push(view(bytes.len() - 96, 96));
        let triangles: [u16; 36] = [
            0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4,
            6, 1, 3, 5, 3, 7, 5,
        ];
        bytes.extend(triangles.into_iter().flat_map(u16::to_le_bytes));
        views.push(view(bytes.len() - 72, 72));
        accessors.push(format!(
            r#"{{"bufferView":{},"componentType":5126,"count":8,"type":"VEC3","min":{:?},"max":{:?}}}"#,
            index * 2,
            min.to_array(),
            max.to_array()
        ));
        accessors.push(format!(
            r#"{{"bufferView":{},"componentType":5123,"count":36,"type":"SCALAR"}}"#,
            index * 2 + 1
        ));
    }
    let each =
        |part: &dyn Fn(usize) -> String| (0..boxes.len()).map(part).collect::<Vec<_>>().join(",");
    let images: Vec<_> = images
        .iter()
        .map(|uri| format!(r#"{{"uri":"{uri}"}}"#))
        .collect();
    let images = if images.is_empty() {
        String::new()
    } else {
        format!(r#""images":[{}],"#, images.join(","))
    };
    let text = format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[{}]}}],
            "nodes":[{}],"meshes":[{}],"materials":[{}],{images}
            "buffers":[{{"uri":"{buffer}","byteLength":{}}}],
            "bufferViews":[{}],"accessors":[{}]}}"#,
        each(&|index| index.to_string()),
        each(&|index| format!(r#"{{"name":"Box {index}","mesh":{index}}}"#)),
        each(&|index| {
            let (positions, indices) = (index * 2, index * 2 + 1);
            format!(
                r#"{{"primitives":[{{"attributes":{{"POSITION":{positions}}},"indices":{indices},"material":{index}}}]}}"#
            )
        }),
        each(&|index| format!(r#"{{"name":"Paint {index}"}}"#)),
        bytes.len(),
        views.join(","),
        accessors.join(","),
    );
    (text, bytes)
}

fn view(offset: usize, length: usize) -> String {
    format!(r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{length}}}"#)
}

/// The same boxes in one self-contained file.
pub(crate) fn box_glb(boxes: &[(Vec3, Vec3)]) -> Vec<u8> {
    let (text, mut buffer) = box_gltf(boxes, "inside", &[]);
    pack_glb(&text.replace(r#""uri":"inside","#, ""), &mut buffer)
}

/// Pack a glTF document into a `.glb`, with this buffer inside.
pub(crate) fn pack_glb(text: &str, buffer: &mut Vec<u8>) -> Vec<u8> {
    let mut text = text.as_bytes().to_vec();
    text.resize(text.len().next_multiple_of(4), b' ');
    buffer.resize(buffer.len().next_multiple_of(4), 0);
    let mut chunks = Vec::new();
    for (chunk, tag) in [(text.as_slice(), b"JSON"), (buffer.as_slice(), b"BIN\0")] {
        if !chunk.is_empty() {
            chunks.extend((chunk.len() as u32).to_le_bytes());
            chunks.extend(tag);
            chunks.extend(chunk);
        }
    }
    let mut file = b"glTF".to_vec();
    file.extend(2_u32.to_le_bytes());
    file.extend((chunks.len() as u32 + 12).to_le_bytes());
    file.extend(chunks);
    file
}
