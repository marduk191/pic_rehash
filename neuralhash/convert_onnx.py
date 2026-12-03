"""Regenerate nnhash_mobilenet3.pth from model.onnx (Apple NeuralHash model).

model.onnx is fetched by build_portable_app.bat from the community
AppleNeuralHash2ONNX mirror on HuggingFace (files extracted from Apple's
macOS Vision framework). Run with the portable python (needs torch +
onnx2pytorch):

    portable_app\\python\\python.exe neuralhash\\convert_onnx.py

Only needed when nnhash_mobilenet3.pth is missing; the build script runs it
automatically.
"""
import os
import torch
import onnx
import onnx2pytorch

here = os.path.dirname(os.path.abspath(__file__))
m = onnx.load(os.path.join(here, "model.onnx"))
model = onnx2pytorch.ConvertModel(m)
model.eval()
torch.save(model, os.path.join(here, "nnhash_mobilenet3.pth"))
print("converted", os.path.join(here, "model.onnx"),
      "-> nnhash_mobilenet3.pth")
