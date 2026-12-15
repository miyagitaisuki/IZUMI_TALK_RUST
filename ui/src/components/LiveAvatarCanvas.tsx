import React, { useEffect, useRef, useState } from "react";
import {
  getAvatarFrameRgba,
  isTauriRuntime,
  notifyWebglContextState,
  startAvatarStream,
  switchAvatarCharacter,
} from "../api/tauriBridge";
import type { AvatarModelInfo, TalkFramePacket } from "../types/izumi";

interface LiveAvatarCanvasProps {
  characterId: string;
  isSpeaking: boolean;
  onPacket?: (packet: TalkFramePacket) => void;
  fallback: React.ReactNode;
}

const FRAME_SIZE = 512;

const VERTEX_SHADER_SRC = `#version 300 es
in vec2 a_pos;
in vec2 a_uv;
out vec2 v_uv;
void main() {
  gl_Position = vec4(a_pos, 0.0, 1.0);
  v_uv = a_uv;
}`;

const FRAGMENT_SHADER_SRC = `#version 300 es
precision mediump float;
uniform sampler2D u_tex;
in vec2 v_uv;
out vec4 outColor;
void main() {
  outColor = texture(u_tex, v_uv);
}`;

interface GlPipeline {
  gl: WebGL2RenderingContext;
  texture: WebGLTexture;
  program: WebGLProgram;
}

function initWebGl2(canvas: HTMLCanvasElement): GlPipeline | null {
  const gl = canvas.getContext("webgl2", {
    alpha: true,
    premultipliedAlpha: false,
    antialias: true,
  });
  if (!gl) {
    return null;
  }

  const compile = (type: number, src: string): WebGLShader | null => {
    const shader = gl.createShader(type);
    if (!shader) return null;
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      gl.deleteShader(shader);
      return null;
    }
    return shader;
  };

  const vs = compile(gl.VERTEX_SHADER, VERTEX_SHADER_SRC);
  const fs = compile(gl.FRAGMENT_SHADER, FRAGMENT_SHADER_SRC);
  if (!vs || !fs) return null;

  const program = gl.createProgram();
  if (!program) return null;
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    gl.deleteProgram(program);
    return null;
  }

  const quad = new Float32Array([
    -1, -1, 0, 1,
     1, -1, 1, 1,
    -1,  1, 0, 0,
     1,  1, 1, 0,
  ]);
  const vbo = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
  gl.bufferData(gl.ARRAY_BUFFER, quad, gl.STATIC_DRAW);

  const posLoc = gl.getAttribLocation(program, "a_pos");
  const uvLoc = gl.getAttribLocation(program, "a_uv");
  gl.enableVertexAttribArray(posLoc);
  gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 16, 0);
  gl.enableVertexAttribArray(uvLoc);
  gl.vertexAttribPointer(uvLoc, 2, gl.FLOAT, false, 16, 8);

  const texture = gl.createTexture();
  if (!texture) return null;
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);

  gl.enable(gl.BLEND);
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  gl.viewport(0, 0, FRAME_SIZE, FRAME_SIZE);

  return { gl, texture, program };
}

export const LiveAvatarCanvas: React.FC<LiveAvatarCanvasProps> = ({
  characterId,
  isSpeaking,
  onPacket,
  fallback,
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const pipelineRef = useRef<GlPipeline | null>(null);
  const inFlightRef = useRef(false);
  const contextLostRef = useRef(false);
  const [modelInfo, setModelInfo] = useState<AvatarModelInfo | null>(null);
  const [packet, setPacket] = useState<TalkFramePacket | null>(null);
  const [failed, setFailed] = useState(false);

  const drawFrame = async () => {
    if (inFlightRef.current || contextLostRef.current) {
      return;
    }
    const pipe = pipelineRef.current;
    if (!pipe) {
      return;
    }
    inFlightRef.current = true;
    try {
      const rgba = await getAvatarFrameRgba(FRAME_SIZE, FRAME_SIZE);
      if (!rgba || rgba.byteLength !== FRAME_SIZE * FRAME_SIZE * 4) {
        return;
      }
      const { gl, texture, program } = pipe;
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.useProgram(program);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA,
        FRAME_SIZE,
        FRAME_SIZE,
        0,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        rgba
      );
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    } catch {
      // Giữ frame cuối nếu đang bận chuyển model
    } finally {
      inFlightRef.current = false;
    }
  };

  useEffect(() => {
    if (!isTauriRuntime()) {
      setFailed(true);
      return;
    }
    let cancelled = false;
    setFailed(false);

    void startAvatarStream((pkt) => {
      if (cancelled) return;
      setPacket(pkt);
      onPacket?.(pkt);
      void drawFrame();
    }, characterId)
      .then((info) => {
        if (cancelled) return;
        if (!info) {
          setFailed(true);
          return;
        }
        setModelInfo(info);
        void drawFrame();
      })
      .catch(() => {
        if (!cancelled) {
          setFailed(true);
        }
      });

    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!isTauriRuntime() || !modelInfo) {
      return;
    }
    if (modelInfo.character_id === characterId.toLowerCase()) {
      return;
    }
    let cancelled = false;
    void switchAvatarCharacter(characterId)
      .then((nextInfo) => {
        if (cancelled || !nextInfo) return;
        setModelInfo(nextInfo);
        setFailed(false);
        void drawFrame();
      })
      .catch(() => {
        if (!cancelled) {
          setFailed(true);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [characterId]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || failed) {
      return;
    }
    pipelineRef.current = initWebGl2(canvas);

    const onLost = (e: Event) => {
      e.preventDefault();
      contextLostRef.current = true;
      void notifyWebglContextState(true);
    };

    const onRestored = () => {
      contextLostRef.current = false;
      pipelineRef.current = initWebGl2(canvas);
      void notifyWebglContextState(false).then(() => {
        void drawFrame();
      });
    };

    canvas.addEventListener("webglcontextlost", onLost);
    canvas.addEventListener("webglcontextrestored", onRestored);
    return () => {
      canvas.removeEventListener("webglcontextlost", onLost);
      canvas.removeEventListener("webglcontextrestored", onRestored);
    };
  }, [failed]);

  if (failed) {
    return <>{fallback}</>;
  }

  return (
    <div
      className={`vn-live-avatar ${isSpeaking ? "is-speaking" : ""}`}
      style={{
        position: "relative",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
      }}
    >
      <canvas
        ref={canvasRef}
        width={FRAME_SIZE}
        height={FRAME_SIZE}
        aria-label={`Avatar 2.5D ${characterId}`}
        style={{
          width: "min(360px, 42vh)",
          height: "min(360px, 42vh)",
          borderRadius: "14px",
        }}
      />
      {modelInfo ? (
        <div
          style={{
            marginTop: "4px",
            fontSize: "11px",
            color: "#cbd5e1",
            background: "rgba(15, 23, 42, 0.72)",
            padding: "2px 8px",
            borderRadius: "999px",
            border: "1px solid rgba(148, 163, 184, 0.25)",
          }}
        >
          {modelInfo.character_id.toUpperCase()} · .p2lrt v2.0 (
          {(modelInfo.file_bytes / (1024 * 1024)).toFixed(2)} MB) ·{" "}
          {packet ? `${packet.expression} · ${packet.hand_pose} · ${packet.viseme}` : "idle"}
        </div>
      ) : null}
    </div>
  );
};
