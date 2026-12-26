// The walrus on his ice floe, made of simple shapes. He looks at the pointer.
import * as T from './three/three.module.min.js';

const calm = matchMedia('(prefers-reduced-motion:reduce)');

export function walrus(canvas) {
  const renderer = new T.WebGLRenderer({ canvas, alpha: true, antialias: true });
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
  const scene = new T.Scene();
  const camera = new T.PerspectiveCamera(30, 1, 1, 60);
  camera.position.set(1.35, 0.4, 14.6);
  camera.lookAt(1.35, -0.75, 0);
  scene.add(new T.HemisphereLight(0xffffff, 0x4f8f78, 1.5));
  const sun = new T.DirectionalLight(0xfff1dc, 2.4);
  sun.position.set(-4, 7, 8);
  scene.add(sun);

  // Three steps of light, like a cartoon.
  const steps = new T.DataTexture(new Uint8Array([130, 205, 255]), 3, 1, T.RedFormat);
  steps.needsUpdate = true;
  const paint = color => new T.MeshToonMaterial({ color, gradientMap: steps });
  const ink = new T.MeshBasicMaterial({ color: 0x3b1a0e, side: T.BackSide });
  const dark = new T.MeshBasicMaterial({ color: 0x2a120a });
  const [fur, skin, cream, tusk] = [0xc9582b, 0xa5441f, 0xffe3bf, 0xfffdf6].map(paint);
  const ball = new T.SphereGeometry(1, 48, 32);

  // A shape with a dark outline: the same one, a little larger and seen from inside.
  function part(parent, geometry, material, at, size, line = 0.05) {
    const group = new T.Group();
    group.position.set(...at);
    const shape = new T.Mesh(geometry, material);
    shape.scale.set(...size);
    group.add(shape);
    if (line) {
      const edge = new T.Mesh(geometry, ink);
      edge.scale.set(...size.map(s => s + line));
      group.add(edge);
    }
    parent.add(group);
    return group;
  }
  const hair = (parent, points, width) => {
    const curve = new T.CatmullRomCurve3(points.map(p => new T.Vector3(...p)));
    parent.add(new T.Mesh(new T.TubeGeometry(curve, 16, width, 8), dark));
  };

  const all = new T.Group();
  scene.add(all);
  const ice = new T.CylinderGeometry(4.3, 4.7, 0.7, 11);
  part(all, ice, paint(0xeaf8f2), [1.3, -3.1, -0.6], [1, 1, 0.62], 0).rotation.y = 0.3;
  part(all, new T.CylinderGeometry(4.7, 4.2, 0.8, 11), paint(0x9fd0bd), [1.3, -3.8, -0.6], [1, 1, 0.62], 0).rotation.y = 0.3;

  const body = part(all, ball, skin, [2.1, -1.35, -1.3], [2.7, 1.45, 1.4]);
  part(all, ball, skin, [4.75, -2.2, -1.1], [0.95, 0.3, 0.55]).rotation.z = 0.5;
  part(all, ball, skin, [4.9, -2.5, -0.5], [0.95, 0.26, 0.5]).rotation.z = 0.12;
  const arm = part(all, ball, fur, [1.75, -2.35, 0.75], [1.05, 0.34, 0.6]);
  arm.rotation.z = -0.12;
  part(all, ball, fur, [-1.35, -2.4, 0.5], [0.85, 0.32, 0.6]).rotation.z = 0.15;

  const head = new T.Group();
  head.position.set(0, -0.35, 0);
  all.add(head);
  part(head, ball, fur, [0, 0, 0], [1.75, 1.85, 1.5]);
  for (const side of [-1, 1]) {
    const tooth = new T.CapsuleGeometry(0.17, 0.85, 8, 20);
    const t = part(head, tooth, tusk, [side * 0.42, -1.55, 1.35], [1, 1, 0.8]);
    t.rotation.set(0.12, 0, side * 0.09);
    part(head, ball, cream, [side * 0.6, -0.62, 1.25], [0.74, 0.62, 0.55]);
    for (const [x, y] of [[0.45, -0.5], [0.72, -0.72], [0.8, -0.42]])
      part(head, ball, dark, [side * x, y, 1.8 - x * 0.12], [0.045, 0.045, 0.03], 0);
    hair(head, [[side * 1.2, -0.5, 1.45], [side * 1.7, -0.42, 1.5], [side * 2.15, -0.22, 1.35]], 0.032);
    hair(head, [[side * 1.2, -0.75, 1.45], [side * 1.7, -0.8, 1.5], [side * 2.15, -0.75, 1.35]], 0.032);
  }
  part(head, ball, dark, [0, -0.2, 1.72], [0.36, 0.25, 0.22], 0);
  part(head, ball, new T.MeshBasicMaterial({ color: 0xffffff }), [-0.12, -0.08, 1.91], [0.08, 0.05, 0.03], 0);
  hair(head, [[-0.25, 1.75, 0], [-0.4, 2.1, 0], [-0.3, 2.4, 0]], 0.045);
  hair(head, [[0, 1.8, 0], [0, 2.2, 0], [0.16, 2.5, 0]], 0.045);
  hair(head, [[0.25, 1.75, 0], [0.4, 2.05, 0], [0.62, 2.2, 0]], 0.045);

  const white = new T.MeshBasicMaterial({ color: 0xffffff });
  const eyes = [-1, 1].map(side => {
    const eye = new T.Group();
    eye.position.set(side * 0.66, 0.45, 1.16);
    part(eye, ball, white, [0, 0, 0], [0.4, 0.44, 0.3], 0.05);
    const pupil = new T.Group();
    part(pupil, ball, dark, [0, 0, 0], [0.22, 0.25, 0.1], 0);
    part(pupil, ball, white, [0.08, 0.1, 0.09], [0.07, 0.07, 0.03], 0);
    eye.add(pupil);
    head.add(eye);
    return { eye, pupil };
  });

  const flakes = new Float32Array(70 * 3).map((_, i) => (Math.random() - 0.5) * [16, 12, 6][i % 3]);
  const snow = new T.Points(
    new T.BufferGeometry().setAttribute('position', new T.BufferAttribute(flakes, 3)),
    new T.PointsMaterial({ color: 0xffffff, size: 0.07, transparent: true, opacity: 0.75 }),
  );
  scene.add(snow);

  // Where he looks, from -1 to 1, and where he should.
  const look = { x: 0, y: 0 }, goal = { x: -0.3, y: -0.1 };
  let moved = -9, jump = 0, speed = 0, last = 0, running = false, visible = true;
  addEventListener('pointermove', e => {
    const box = canvas.getBoundingClientRect();
    const reach = Math.max(innerWidth, innerHeight) / 2;
    const clamp = v => Math.max(-1, Math.min(1, v));
    goal.x = clamp((e.clientX - box.left - box.width * 0.42) / reach);
    goal.y = clamp((e.clientY - box.top - box.height * 0.42) / reach);
    moved = performance.now() / 1000;
  }, { passive: true });
  canvas.addEventListener('click', () => { if (!jump) speed = 5; });

  function draw(now) {
    const t = now / 1000, step = Math.min(t - last, 0.05);
    last = t;
    if (t - moved > 4) {
      // Nobody moves the pointer: he looks around by himself.
      goal.x = Math.sin(t * 0.7) * 0.6;
      goal.y = Math.sin(t * 0.43) * 0.3;
    }
    const ease = 1 - Math.exp(-step * 9);
    look.x += (goal.x - look.x) * ease;
    look.y += (goal.y - look.y) * ease;
    pose(t);
    speed -= 14 * step;
    jump = Math.max(0, jump + speed * step);
    if (!jump) speed = 0;
    for (let i = 1; i < flakes.length; i += 3) {
      flakes[i] -= step * (0.35 + (i % 7) * 0.05);
      if (flakes[i] < -6) flakes[i] = 6;
    }
    snow.geometry.attributes.position.needsUpdate = true;
    renderer.render(scene, camera);
  }
  function pose(t) {
    const far = Math.min(1, 1 / (Math.hypot(look.x, look.y) || 1));
    for (const { eye, pupil } of eyes) {
      pupil.position.set(look.x * far * 0.17, -look.y * far * 0.18, 0.26);
      eye.scale.y = t % 4.6 < 0.13 ? 0.08 : 1;
    }
    head.rotation.set(look.y * 0.22, look.x * 0.42, Math.sin(t * 0.9) * 0.02);
    head.position.y = -0.35 + jump;
    body.scale.y = 1 + Math.sin(t * 1.7) * 0.015;
    arm.rotation.z = -0.12 + jump * 0.5;
    all.rotation.z = Math.sin(t * 0.8) * 0.018;
    all.position.y = Math.sin(t * 1.1) * 0.07;
  }

  function size() {
    const { clientWidth: w, clientHeight: h } = canvas;
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    if (!running) { pose(1); renderer.render(scene, camera); }
  }
  // Nothing is drawn while he cannot be seen, or when motion is unwanted.
  function decide() {
    const wanted = visible && !document.hidden && !calm.matches;
    if (wanted == running) return;
    running = wanted;
    last = performance.now() / 1000;
    renderer.setAnimationLoop(running ? draw : null);
  }
  new ResizeObserver(size).observe(canvas);
  new IntersectionObserver(([e]) => { visible = e.isIntersecting; decide(); }).observe(canvas);
  document.addEventListener('visibilitychange', decide);
  calm.addEventListener('change', decide);
  size();
  decide();
  return { look };
}
