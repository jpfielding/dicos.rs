# Voxelization Algorithm

Convert a Blender scene to a 3D voxel grid suitable for DICOS CT export.

## Configuration

Use a 256 × 256 × 128 grid from (−0.32, −0.22, −0.01) to (0.32, 0.22, 0.25) meters and a two-voxel shell.

## Algorithm

### Phase 1: Build BVH Trees

For every MESH/CURVE object with a non-zero density:

Transform the evaluated mesh to world coordinates before constructing the bounding volume hierarchy.

### Phase 2: Point-in-Mesh Test

Cast a ray along positive Z. Advance 0.1 mm after each hit and stop after 20 hits or a miss. An odd hit count indicates an interior point.

### Phase 3: Tray Mask (Solid)

Sample every voxel in tray bounding box. Mark inside voxels in `tray_mask` bytearray.

### Phase 4: Bag Mask (Solid, Tray-Excluded)

Sample every voxel in bag bounding box. Skip any voxel where `tray_mask[idx] == 1`. Mark inside voxels in `bag_mask`.

### Phase 5: Shell Extraction

For tray and bag, extract only surface voxels using 6-probe method:

Probe both directions along each axis at the shell thickness. Treat an interior voxel as surface if any probe falls outside.

Write shell voxels to volume at the object's density value.

### Phase 6: Internal Objects

Sort by density descending. For each object, sample its bounding box and fill voxels where `volume[idx] < density` and point is inside mesh.

## Axis Convention (Security CT / Tray-on-Belt)

The voxel grid axes are locked to the screening tray on a conveyor belt:

```
X = belt direction / tray long side (660mm) → Width  (256 voxels) → SLICE AXIS
Y = across belt / tray short side (420mm)   → Height (256 voxels)
Z = up/down (gravity)                       → Depth  (128 voxels, Z=0 at tray floor)
```

The CT gantry rotates around the belt axis (X). Native CT slices are perpendicular to belt motion.

### Three Standard Views (Security CT Convention)

| View | Plane | Slice Through | Horizontal | Vertical | Notes |
|------|-------|--------------|-----------|----------|-------|
| **Axial** (native) | YZ at X | Along belt (X) | Tray short side (Y) | Height (Z), tray at bottom | Native CT slice, perpendicular to belt |
| **Sagittal** | XZ at Y | Across belt (Y) | Tray long side (X) | Height (Z), tray at bottom | Side view along belt |
| **Coronal** | XY at Z | Top-down (Z) | Tray long side (X) | Tray short side (Y) | Bird's eye view of tray |

**Axial is the native frame format.** Each DICOS frame is one YZ slice at a belt position X. Sagittal and coronal are reconstructed from the volume.

For axial and sagittal views, Z is flipped so row 0 = top of scene and the last row = tray floor. This puts the tray at the bottom of the displayed image.

### DICOM Orientation Tags

```
ImageOrientationPatient = [0,0,-1, 0,1,0]  — rows along -Z (tray at bottom), columns along Y
ImagePositionPatient    = [originX, originY, originZ]
PixelSpacing            = [spacingZ, spacingY]  — [row_spacing=Z, col_spacing=Y]
SliceThickness          = spacingX              — slices along belt (X)
SpacingBetweenSlices    = spacingX
NumberOfFrames          = Width (X dimension)
Rows                    = Depth (Z dimension)
Columns                 = Height (Y dimension)
```

## Output Format

Raw binary file:

| Offset | Type | Field |
|--------|------|-------|
| 0 | uint32 x3 | width (X), height (Y), depth (Z) |
| 12 | float64 x3 | spacingX, spacingY, spacingZ (mm) |
| 36 | float64 x3 | originX, originY, originZ (mm) |
| 60 | uint16[W*H*D] | voxel data (Z-major: `idx = z*W*H + y*W + x`) |

## Performance Notes

- Full 256x256x128 voxelization takes ~20s in Blender Python
- The shell extraction (Phase 5) is the bottleneck for large objects like CarryOnBag
- 6-probe method is O(6) per voxel vs O(N^3) for full neighborhood check
- Keep all phases in a single `execute_blender_code` call to preserve variables
