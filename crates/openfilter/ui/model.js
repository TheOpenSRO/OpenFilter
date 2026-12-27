// A disposable WebGL view of a posed mesh. No API, credentials, or archive
// access. Camera and lighting follow paper_doll.gd and player_portrait.gd,
// with neutral light since an inspection has no live zone or time of day.
globalThis.OpenSROModel = (() => {
  'use strict';

  const vertex = `#version 300 es
    layout(location=0) in vec3 position;
    layout(location=1) in vec3 normal;
    layout(location=2) in vec2 uv;
    uniform vec2 turn;
    uniform vec2 focal;
    out vec2 coords;
    out float light;
    vec3 rotateY(vec3 p) {
      return vec3(turn.x*p.x+turn.y*p.z, p.y, turn.x*p.z-turn.y*p.x);
    }
    void main() {
      vec3 p = rotateY(position);
      float distanceToEye = 40.0 - p.z;
      gl_Position = vec4(focal * vec2(p.x, p.y - 9.0),
        (101.0*distanceToEye - 200.0)/99.0, distanceToEye);
      coords = uv;
      vec3 n = normalize(rotateY(normal));
      light = 0.72 + 0.8 * max(0.0, dot(n, vec3(0.707107, 0.707107, 0.0)));
    }`;
  const fragment = `#version 300 es
    precision highp float;
    uniform sampler2D diffuse;
    uniform float cutout;
    uniform bool translucent;
    uniform sampler2D effect;
    uniform vec3 tint;
    uniform vec2 offsetUV;
    uniform int blendMode;
    in vec2 coords;
    in float light;
    out vec4 colour;
    void main() {
      vec4 texel = texture(diffuse, coords);
      if (texel.a < cutout) discard;
      vec3 base = min(vec3(1.0), texel.rgb * light);
      if (blendMode != 0) {
        vec3 added = min(vec3(1.0), texture(effect, coords + offsetUV).rgb * tint);
        base += added;
        if (blendMode == 2) base = 2.0 * base - 1.0;
      }
      colour = vec4(base, translucent ? texel.a : 1.0);
    }`;

  function mount(host, scene) {
    if (!scene?.parts?.length || !scene.textures?.length) return null;
    const canvas = document.createElement('canvas');
    const gl = canvas.getContext('webgl2', { alpha: true, antialias: true });
    if (!gl) return null;
    canvas.tabIndex = 0;
    canvas.style.width = canvas.style.height = "100%";
    canvas.setAttribute('role', 'img');
    canvas.setAttribute('aria-label', '3D character. Drag or use the arrow keys to rotate. Plus and minus zoom. Home resets the view.');
    const images = [];
    let disposed = false, observer, frame, yaw = 0, zoom = 1, drag;
    function dispose() {
      if (disposed) return;
      disposed = true;
      observer?.disconnect();
      cancelAnimationFrame(frame);
      for (const img of images) img.onload = img.onerror = null;
      canvas.remove();
      gl.getExtension('WEBGL_lose_context')?.loseContext();
    }

    try {
      const program = gl.createProgram();
      for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
        const shader = gl.createShader(type);
        gl.shaderSource(shader, source);
        gl.compileShader(shader);
        gl.attachShader(program, shader);
        gl.deleteShader(shader);
      }
      gl.linkProgram(program);
      if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw Error('WebGL unavailable');
      gl.useProgram(program);
      gl.enable(gl.DEPTH_TEST);
      const turn = gl.getUniformLocation(program, 'turn');
      const focal = gl.getUniformLocation(program, 'focal');
      const location = key => gl.getUniformLocation(program, key);
      const alpha = location('cutout'), blend = location('blendMode');
      const tint = location('tint'), offset = location('offsetUV');
      gl.uniform1i(location('effect'), 1);
      const translucent = location('translucent');
      const modes = new Map([
        ['add', [gl.SRC_ALPHA, gl.ONE]], ['add_one', [gl.ONE, gl.ONE]],
        ['mix', [gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA]], ['mul', [gl.DST_COLOR, gl.ZERO]],
      ]);
      let extentX = 0, extentY = 0;
      const textures = scene.textures.map(() => gl.createTexture());
      const parts = scene.parts.map(part => {
        const vao = gl.createVertexArray();
        gl.bindVertexArray(vao);
        const count = part.positions.length / 3;
        if (!count || part.normals.length !== count * 3 || part.uvs.length !== count * 2 ||
            !part.indices.length || !textures[part.texture]) throw Error('Incomplete model');
        // Keep the inventory camera for normal outfits. Fit tall hats and
        // oversized weapons in the starting view without bouncing on drag.
        const xyz = part.positions;
        for (let i = 0; i < xyz.length; i += 3) {
          const depth = Math.max(1, 40 - xyz[i + 2]);
          extentX = Math.max(extentX, Math.abs(xyz[i]) / depth);
          extentY = Math.max(extentY, Math.abs(xyz[i + 1] - 9) / depth);
        }
        [part.positions, part.normals, part.uvs].forEach((values, i) => {
          gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
          gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(values), gl.STATIC_DRAW);
          gl.vertexAttribPointer(i, i === 2 ? 2 : 3, gl.FLOAT, false, 0, 0);
          gl.enableVertexAttribArray(i);
        });
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
        gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(part.indices), gl.STATIC_DRAW);
        const glow = textures[part.glow_texture] && part.glow_period > 0 ? {
          texture: textures[part.glow_texture], a: part.glow_c1, b: part.glow_c2,
          period: part.glow_period, speed: part.glow_speed, multiplier: part.glow_mul,
          mode: part.glow_signed ? 2 : 1,
        } : null;
        return { vao, texture: textures[part.texture], size: part.indices.length,
          alpha: (part.alpha_test || 0) / 255, glow, blend: modes.get(part.blend) };
      });

      parts.sort((a, b) => Number(!!a.blend) - Number(!!b.blend));
      let pending = textures.length;
      const animate = parts.some(p => p.glow) && !matchMedia('(prefers-reduced-motion: reduce)').matches;
      const start = performance.now();
      function draw(now) {
        frame = 0;
        if (disposed || pending || !canvas.clientWidth || !canvas.clientHeight) return;
        const ratio = Math.min(3, Math.max(1.5, window.devicePixelRatio || 1));
        const w = Math.round(canvas.clientWidth * ratio), h = Math.round(canvas.clientHeight * ratio);
        if (canvas.width !== w || canvas.height !== h) {
          canvas.width = w;
          canvas.height = h;
          gl.viewport(0, 0, w, h);
        }
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        const f = zoom * Math.min(1 / Math.tan(Math.PI / 12), 0.96 * w / h / extentX, 0.96 / extentY);
        gl.uniform2f(focal, f * h / w, f);
        gl.uniform2f(turn, Math.cos(yaw), Math.sin(yaw));
        for (const part of parts) {
          gl.bindVertexArray(part.vao);
          gl.bindTexture(gl.TEXTURE_2D, part.texture);
          gl.uniform1f(alpha, part.alpha);
          gl.uniform1i(translucent, !!part.blend);
          if (part.blend) {
            gl.enable(gl.BLEND);
            gl.depthMask(false);
            gl.blendFuncSeparate(...part.blend, gl.ZERO, gl.ONE);
          }
          const g = part.glow;
          gl.uniform1i(blend, g ? g.mode : 0);
          gl.activeTexture(gl.TEXTURE1);
          gl.bindTexture(gl.TEXTURE_2D, g ? g.texture : part.texture);
          gl.activeTexture(gl.TEXTURE0);
          if (g) {
            const t = animate ? (now - start) / 1000 : 0;
            const phase = 1 - Math.abs((t / g.period) % 2 - 1);
            const at = i => Math.round(255 * (g.a[i] + (g.b[i] - g.a[i]) * phase)) * g.multiplier / 255;
            gl.uniform3f(tint, at(0), at(1), at(2));
            gl.uniform2f(offset, (g.speed[0] * t) % 1, (g.speed[1] * t) % 1);
          }
          gl.drawElements(gl.TRIANGLES, part.size, gl.UNSIGNED_INT, 0);
        }
        gl.depthMask(true);
        gl.disable(gl.BLEND);
        if (animate && canvas.isConnected) refresh();
      }
      function refresh() {
        if (!frame && !disposed) frame = requestAnimationFrame(draw);
      }

      scene.textures.forEach((png, i) => {
        const img = new Image();
        images.push(img);
        img.onload = () => {
          gl.bindTexture(gl.TEXTURE_2D, textures[i]);
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
          gl.generateMipmap(gl.TEXTURE_2D);
          img.onload = img.onerror = null;
          if (!--pending) {
            images.length = 0;
            refresh();
          }
        };
        img.onerror = dispose;
        img.src = 'data:image/png;base64,' + png;
      });
      canvas.addEventListener('pointerdown', e => {
        if (!e.isPrimary || e.button !== 0) return;
        canvas.setPointerCapture(e.pointerId);
        drag = { id: e.pointerId, x: e.clientX, yaw };
      });
      canvas.addEventListener('pointermove', e => {
        if (drag?.id !== e.pointerId) return;
        yaw = drag.yaw + (e.clientX - drag.x) * Math.PI * 2 / canvas.clientWidth;
        refresh();
      });
      canvas.onlostpointercapture = () => { drag = null; };
      canvas.ondblclick = () => { yaw = 0; zoom = 1; refresh(); };
      canvas.onkeydown = e => {
        if (e.key === 'Home') { yaw = 0; zoom = 1; }
        else if (e.key === '+' || e.key === '=') zoom = Math.min(2, zoom + 0.1);
        else if (e.key === '-') zoom = Math.max(0.5, zoom - 0.1);
        else if (e.key === 'ArrowRight') yaw += Math.PI / 12;
        else if (e.key === 'ArrowLeft') yaw -= Math.PI / 12;
        else return;
        e.preventDefault();
        refresh();
      };
      host.append(canvas);
      observer = new ResizeObserver(refresh);
      observer.observe(host);
      return dispose;
    } catch {
      dispose();
      return null;
    }
  }
  return { mount };
})();
