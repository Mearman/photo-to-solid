// Mentions of WebSfM in a comment are no stage.
export function spanOf(depths) {
  return [Math.min(...depths), Math.max(...depths)];
}

export function render(scene, canvas) {
  const context = canvas.getContext('webgpu');
  for (const part of scene.parts) part.draw(context);
}
