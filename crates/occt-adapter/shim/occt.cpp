// The C interface through which `crates/occt-adapter` calls OCCT. Each function converts its arguments, calls the library, and copies the result. This file and OCCT are the replaceable libraries of A-016, so nothing else of the application is in them.
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakeWire.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepFilletAPI_MakeChamfer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <BRepGProp.hxx>
#include <BRepGProp_Face.hxx>
#include <BRepLib.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepPrimAPI_MakeRevol.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GC_MakeArcOfCircle.hxx>
#include <GProp_GProps.hxx>
#include <GeomAPI_ProjectPointOnSurf.hxx>
#include <Message.hxx>
#include <Message_Messenger.hxx>
#include <NCollection_IndexedDataMap.hxx>
#include <NCollection_IndexedMap.hxx>
#include <Poly_Triangulation.hxx>
#include <STEPControl_Reader.hxx>
#include <STEPControl_Writer.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>
#include <TopExp.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS.hxx>
#include <gp_Circ.hxx>
#include <gp_Cone.hxx>
#include <gp_Cylinder.hxx>
#include <gp_Pln.hxx>
#include <gp_Sphere.hxx>
#include <gp_Torus.hxx>

#include <algorithm>
#include <memory>
#include <new>
#include <sstream>
#include <stdexcept>
#include <string>

#if defined(_WIN32)
#define EXPORTED extern "C" __declspec(dllexport)
#else
#define EXPORTED extern "C" __attribute__((visibility("default")))
#endif

#ifndef PHOTO_TO_SOLID_MARKER
#define PHOTO_TO_SOLID_MARKER ""
#endif

using Shapes = NCollection_IndexedMap<TopoDS_Shape, TopTools_ShapeMapHasher>;
using Beside = NCollection_IndexedDataMap<TopoDS_Shape, NCollection_List<TopoDS_Shape>, TopTools_ShapeMapHasher>;

struct Solid {
  // The solid, and the one that a file gave back.
  TopoDS_Shape shape;
  TopoDS_Shape read;
  // The profile that is being drawn.
  std::unique_ptr<BRepBuilderAPI_MakeWire> wire;
  std::unique_ptr<BRepBuilderAPI_MakeFace> face;
  std::unique_ptr<BRepFilletAPI_MakeFillet> fillet;
  std::unique_ptr<BRepFilletAPI_MakeChamfer> chamfer;
  // The numbered faces and edges, which `p2s_faces` and `p2s_edges` renew.
  Shapes faces;
  Shapes edges;
  Beside beside;
  occ::handle<Poly_Triangulation> piece;
  gp_Trsf place;
  std::string error;
  std::string file;
};

namespace {

// Runs `act` and turns what the library throws into the text that `p2s_error` gives.
template <class Act>
int Told(Solid* solid, Act act) {
  try {
    solid->error.clear();
    act();
    return 0;
  } catch (const Standard_Failure& failure) {
    solid->error = failure.what();
  } catch (const std::exception& failure) {
    solid->error = failure.what();
  } catch (...) {
  }
  if (solid->error.empty()) solid->error = "the library failed without a reason";
  return 1;
}

void Require(bool holds, const char* reason) {
  if (!holds) throw std::runtime_error(reason);
}

gp_Pnt Point(const double* p) { return gp_Pnt(p[0], p[1], p[2]); }

gp_Dir Direction(const double* p) { return gp_Dir(p[0], p[1], p[2]); }

void Copy(const gp_XYZ& from, double* to) {
  to[0] = from.X();
  to[1] = from.Y();
  to[2] = from.Z();
}

void Draw(Solid* solid, const TopoDS_Edge& edge) {
  if (!solid->wire) solid->wire = std::make_unique<BRepBuilderAPI_MakeWire>();
  solid->wire->Add(edge);
}

// Joins a sweep to the solid. Faces on one surface become one.
void Join(Solid* solid, const TopoDS_Shape& swept, int boolean) {
  TopoDS_Solid own = TopoDS::Solid(swept);
  BRepLib::OrientClosedSolid(own);
  solid->face.reset();
  if (solid->shape.IsNull()) {
    solid->shape = own;
    return;
  }
  std::unique_ptr<BRepAlgoAPI_BooleanOperation> operation;
  if (boolean == 0) operation = std::make_unique<BRepAlgoAPI_Fuse>(solid->shape, own);
  if (boolean == 1) operation = std::make_unique<BRepAlgoAPI_Cut>(solid->shape, own);
  if (boolean == 2) operation = std::make_unique<BRepAlgoAPI_Common>(solid->shape, own);
  Require(operation && operation->IsDone() && !operation->HasErrors(), "the library could not join the solids");
  operation->SimplifyResult();
  solid->shape = operation->Shape();
}

void Copy(double kind, const gp_Pnt& at, const gp_Dir& along, double first, double second, double* to) {
  to[0] = kind;
  Copy(at.XYZ(), &to[1]);
  Copy(along.XYZ(), &to[4]);
  to[7] = first;
  to[8] = second;
}

// The outward normal of a face where it is nearest to a point.
void Outward(const TopoDS_Shape& shape, const gp_Pnt& point, double* to) {
  const TopoDS_Face face = TopoDS::Face(shape);
  double u = 0, v = 0;
  GeomAPI_ProjectPointOnSurf(point, BRep_Tool::Surface(face)).LowerDistanceParameters(u, v);
  gp_Pnt at;
  gp_Vec normal;
  BRepGProp_Face(face).Normal(u, v, at, normal);
  Copy(gp_Dir(normal).XYZ(), to);
}

}  // namespace

EXPORTED const char* p2s_version() { return OCC_VERSION_COMPLETE PHOTO_TO_SOLID_MARKER; }

EXPORTED Solid* p2s_open() {
  // The library reports on standard output, which belongs to the application.
  Message::DefaultMessenger()->ChangePrinters().Clear();
  return new (std::nothrow) Solid();
}

EXPORTED void p2s_close(Solid* solid) { delete solid; }

EXPORTED const char* p2s_error(const Solid* solid) { return solid->error.c_str(); }

// Draws a line between two points, an arc through three, or a circle with a centre, an axis, and a radius.
EXPORTED int p2s_line(Solid* solid, const double* numbers) {
  return Told(solid, [&] { Draw(solid, BRepBuilderAPI_MakeEdge(Point(numbers), Point(&numbers[3]))); });
}

EXPORTED int p2s_arc(Solid* solid, const double* numbers) {
  return Told(solid, [&] { Draw(solid, BRepBuilderAPI_MakeEdge(GC_MakeArcOfCircle(Point(numbers), Point(&numbers[3]), Point(&numbers[6])).Value())); });
}

EXPORTED int p2s_circle(Solid* solid, const double* numbers) {
  return Told(solid, [&] { Draw(solid, BRepBuilderAPI_MakeEdge(gp_Circ(gp_Ax2(Point(numbers), Direction(&numbers[3])), numbers[6]))); });
}

// Ends a loop: the first one bounds the profile, and every later one is a hole in it.
EXPORTED int p2s_loop(Solid* solid) {
  return Told(solid, [&] {
    Require(solid->wire != nullptr, "a loop has no curve");
    const TopoDS_Wire wire = solid->wire->Wire();
    solid->wire.reset();
    if (solid->face) {
      solid->face->Add(wire);
    } else {
      solid->face = std::make_unique<BRepBuilderAPI_MakeFace>(wire, true);
    }
  });
}

// Moves the profile along a vector.
EXPORTED int p2s_straight(Solid* solid, const double* vector, int boolean) {
  return Told(solid, [&] {
    Require(solid->face != nullptr, "there is no profile");
    Join(solid, BRepPrimAPI_MakePrism(solid->face->Face(), gp_Vec(vector[0], vector[1], vector[2])).Shape(), boolean);
  });
}

// Turns the profile round an axis, by an angle in radians or, where `whole` is set, once round.
EXPORTED int p2s_round(Solid* solid, const double* axis, double angle, int whole, int boolean) {
  return Told(solid, [&] {
    Require(solid->face != nullptr, "there is no profile");
    const gp_Ax1 line(Point(axis), Direction(&axis[3]));
    const TopoDS_Face face = solid->face->Face();
    Join(solid, whole != 0 ? BRepPrimAPI_MakeRevol(face, line).Shape() : BRepPrimAPI_MakeRevol(face, line, angle).Shape(), boolean);
  });
}

// Starts a fillet or a chamfer, adds a numbered edge to it, and ends it. An edge that goes on smoothly from an earlier one is already part of its contour.
EXPORTED int p2s_blend(Solid* solid, int bevel) {
  return Told(solid, [&] {
    solid->fillet.reset();
    solid->chamfer.reset();
    if (bevel != 0) {
      solid->chamfer = std::make_unique<BRepFilletAPI_MakeChamfer>(solid->shape);
    } else {
      solid->fillet = std::make_unique<BRepFilletAPI_MakeFillet>(solid->shape);
    }
  });
}

EXPORTED int p2s_blend_edge(Solid* solid, int number, double size) {
  return Told(solid, [&] {
    const TopoDS_Edge edge = TopoDS::Edge(solid->edges(number));
    if (solid->fillet && solid->fillet->Contour(edge) == 0) solid->fillet->Add(size, edge);
    if (solid->chamfer && solid->chamfer->Contour(edge) == 0) solid->chamfer->Add(size, edge);
  });
}

EXPORTED int p2s_blended(Solid* solid) {
  return Told(solid, [&] {
    if (solid->fillet) {
      solid->fillet->Build();
      Require(solid->fillet->IsDone(), "the library could not round the edges");
      solid->shape = solid->fillet->Shape();
    }
    if (solid->chamfer) {
      solid->chamfer->Build();
      Require(solid->chamfer->IsDone(), "the library could not bevel the edges");
      solid->shape = solid->chamfer->Shape();
    }
    solid->fillet.reset();
    solid->chamfer.reset();
    // A chamfer states a rough tolerance for its corners. This measures how far the parts really are from each other.
    BRepLib::UpdateTolerances(solid->shape, true);
  });
}

// Numbers the edges from one.
EXPORTED int p2s_edges(Solid* solid, int* count) {
  return Told(solid, [&] {
    solid->edges.Clear();
    solid->beside.Clear();
    TopExp::MapShapes(solid->shape, TopAbs_EDGE, solid->edges);
    TopExp::MapShapesAndUniqueAncestors(solid->shape, TopAbs_EDGE, TopAbs_FACE, solid->beside);
    *count = solid->edges.Extent();
  });
}

// The kind of an edge's curve, or -1 for an edge that does not lie between two faces, and its first and last parameter.
EXPORTED int p2s_edge(Solid* solid, int number, int* kind, double* range) {
  return Told(solid, [&] {
    const TopoDS_Edge edge = TopoDS::Edge(solid->edges(number));
    *kind = -1;
    if (BRep_Tool::Degenerated(edge) || solid->beside.FindFromKey(edge).Extent() != 2) return;
    const BRepAdaptor_Curve curve(edge);
    range[0] = curve.FirstParameter();
    range[1] = curve.LastParameter();
    *kind = 2;
    if (curve.GetType() == GeomAbs_Line) *kind = 0;
    if (curve.GetType() == GeomAbs_Circle) *kind = 1;
  });
}

EXPORTED int p2s_edge_point(Solid* solid, int number, double parameter, double* out) {
  return Told(solid, [&] { Copy(BRepAdaptor_Curve(TopoDS::Edge(solid->edges(number))).Value(parameter).XYZ(), out); });
}

// The centre and the axis of an edge on a circle.
EXPORTED int p2s_edge_circle(Solid* solid, int number, double* out) {
  return Told(solid, [&] {
    const gp_Circ circle = BRepAdaptor_Curve(TopoDS::Edge(solid->edges(number))).Circle();
    Copy(circle.Location().XYZ(), out);
    Copy(circle.Axis().Direction().XYZ(), &out[3]);
  });
}

// The outward normals of both faces beside an edge at a point of it.
EXPORTED int p2s_edge_normals(Solid* solid, int number, const double* point, double* out) {
  return Told(solid, [&] {
    const auto& faces = solid->beside.FindFromKey(solid->edges(number));
    Outward(faces.First(), Point(point), out);
    Outward(faces.Last(), Point(point), &out[3]);
  });
}

// Whether the solid is one valid shape, its largest tolerance, and its volume.
EXPORTED int p2s_check(Solid* solid, int* valid, double* tolerance, double* volume) {
  return Told(solid, [&] {
    Shapes solids;
    TopExp::MapShapes(solid->shape, TopAbs_SOLID, solids);
    *valid = 0;
    *volume = 0;
    *tolerance = std::max({BRep_Tool::MaxTolerance(solid->shape, TopAbs_FACE), BRep_Tool::MaxTolerance(solid->shape, TopAbs_EDGE), BRep_Tool::MaxTolerance(solid->shape, TopAbs_VERTEX)});
    if (solids.IsEmpty()) return;
    GProp_GProps measured;
    BRepGProp::VolumeProperties(solid->shape, measured);
    *volume = measured.Mass();
    *valid = BRepCheck_Analyzer(solid->shape, true, false, true).IsValid() ? 1 : 0;
  });
}

// Numbers the faces of the solid, or of the one that a file gave back, from one.
EXPORTED int p2s_faces(Solid* solid, int read, int* count) {
  return Told(solid, [&] {
    solid->faces.Clear();
    TopExp::MapShapes(read != 0 ? solid->read : solid->shape, TopAbs_FACE, solid->faces);
    *count = solid->faces.Extent();
  });
}

// Sixteen numbers of a face: the kind of its surface with a point, a direction, and two measures, its bounds, and its signed area. The measures of a cone are its half angle and nothing.
EXPORTED int p2s_face(Solid* solid, int number, double* out) {
  return Told(solid, [&] {
    const TopoDS_Face face = TopoDS::Face(solid->faces(number));
    const BRepAdaptor_Surface surface(face, false);
    Copy(5, gp_Pnt(), gp::DZ(), 0, 0, out);
    if (surface.GetType() == GeomAbs_Plane) Copy(0, surface.Plane().Location(), surface.Plane().Axis().Direction(), 0, 0, out);
    if (surface.GetType() == GeomAbs_Cylinder) Copy(1, surface.Cylinder().Location(), surface.Cylinder().Axis().Direction(), surface.Cylinder().Radius(), 0, out);
    if (surface.GetType() == GeomAbs_Cone) Copy(2, surface.Cone().Apex(), surface.Cone().Axis().Direction(), surface.Cone().SemiAngle(), 0, out);
    if (surface.GetType() == GeomAbs_Sphere) Copy(3, surface.Sphere().Location(), gp::DZ(), surface.Sphere().Radius(), 0, out);
    if (surface.GetType() == GeomAbs_Torus) Copy(4, surface.Torus().Location(), surface.Torus().Axis().Direction(), surface.Torus().MajorRadius(), surface.Torus().MinorRadius(), out);
    Bnd_Box box;
    BRepBndLib::AddOptimal(face, box, false, false);
    Copy(box.CornerMin().XYZ(), &out[9]);
    Copy(box.CornerMax().XYZ(), &out[12]);
    GProp_GProps measured;
    BRepGProp::SurfaceProperties(face, measured);
    out[15] = measured.Mass();
  });
}

// Divides the solid into triangles, no farther from it than a chord and with no larger turn than an angle in radians.
EXPORTED int p2s_divide(Solid* solid, double chord, double angle) {
  return Told(solid, [&] { Require(BRepMesh_IncrementalMesh(solid->shape, chord, false, angle, false).IsDone(), "the library could not divide the solid into triangles"); });
}

// Chooses the triangles of a numbered face, and gives the numbers of its nodes and triangles and whether these are to be turned round.
EXPORTED int p2s_piece(Solid* solid, int number, int* nodes, int* triangles, int* reversed) {
  return Told(solid, [&] {
    const TopoDS_Face face = TopoDS::Face(solid->faces(number));
    TopLoc_Location place;
    solid->piece = BRep_Tool::Triangulation(face, place);
    Require(!solid->piece.IsNull(), "a face has no triangles");
    solid->place = place.Transformation();
    *nodes = solid->piece->NbNodes();
    *triangles = solid->piece->NbTriangles();
    *reversed = face.Orientation() == TopAbs_REVERSED ? 1 : 0;
  });
}

EXPORTED int p2s_node(Solid* solid, int number, double* out) {
  return Told(solid, [&] { Copy(solid->piece->Node(number).Transformed(solid->place).XYZ(), out); });
}

EXPORTED int p2s_triangle(Solid* solid, int number, int* out) {
  return Told(solid, [&] { solid->piece->Triangle(number).Get(out[0], out[1], out[2]); });
}

EXPORTED int p2s_write(Solid* solid, const char** bytes, size_t* length) {
  return Told(solid, [&] {
    STEPControl_Writer writer;
    Require(writer.Transfer(solid->shape, STEPControl_AsIs) == IFSelect_RetDone, "the library could not translate the solid to STEP");
    std::ostringstream file;
    Require(writer.WriteStream(file) == IFSelect_RetDone, "the library could not write the STEP file");
    solid->file = file.str();
    *bytes = solid->file.data();
    *length = solid->file.size();
  });
}

EXPORTED int p2s_read(Solid* solid, const char* bytes, size_t length) {
  return Told(solid, [&] {
    std::istringstream file(std::string(bytes, length));
    STEPControl_Reader reader;
    Require(reader.ReadStream("export.step", file) == IFSelect_RetDone, "the library could not read the STEP file back");
    reader.TransferRoots();
    solid->read = reader.OneShape();
  });
}
