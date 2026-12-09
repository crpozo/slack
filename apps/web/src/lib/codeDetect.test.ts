import { describe, expect, it } from "vitest";
import { copyableCode, fencedCode, looksLikeCode } from "./codeDetect";

const TERMINAL = `~ $ aws sso-admin list-instances --region us-east-2
{
    "Instances": [
        {
            "InstanceArn": "arn:aws:sso:::instance/ssoins-0000000000000000",
            "Status": "ACTIVE",
            "Regions": [
                {
                    "RegionName": "us-east-2",
                    "IsPrimaryRegion": true
                }
            ]
        }
    ]
}
~ $`;

describe("code in a message", () => {
  it("recognises terminal output, JSON and snippets", () => {
    expect(looksLikeCode(TERMINAL)).toBe(true);
    expect(looksLikeCode('{"a": 1, "b": [2, 3]}')).toBe(true);
    expect(
      looksLikeCode(
        "const total = items.reduce((n, i) => n + i.price, 0);\nif (total > 100) {\n  applyDiscount(total);\n}",
      ),
    ).toBe(true);
    expect(looksLikeCode("git checkout main\ngit pull\npnpm install\npnpm test")).toBe(true);
  });

  it("leaves conversation alone, even with several lines, a list or a colon", () => {
    expect(
      looksLikeCode("Hola equipo,\nya está subido todo a staging.\nAvísenme si ven algo raro."),
    ).toBe(false);
    expect(
      looksLikeCode("Pendientes:\n- revisar el login\n- escribir a Marta\n- cerrar el ticket"),
    ).toBe(false);
    expect(looksLikeCode("ok")).toBe(false);
    expect(looksLikeCode("Nota: el cliente dijo que sí; mañana firmamos, creo.")).toBe(false);
    // Already fenced: the fences say it.
    expect(looksLikeCode("```\nconst a = 1;\n```")).toBe(false);
  });

  it("the copy button takes the code: a fenced block's inside, or the whole paste", () => {
    expect(fencedCode("mira:\n```ts\nconst a = 1;\n```\ny\n```\nb()\n```")).toBe(
      "const a = 1;\n\nb()",
    );
    expect(copyableCode("mira:\n```\nconst a = 1;\n```")).toBe("const a = 1;");
    expect(copyableCode(TERMINAL)).toBe(TERMINAL);
    expect(copyableCode("Hola, ¿cómo vas?")).toBeNull();
  });
});
