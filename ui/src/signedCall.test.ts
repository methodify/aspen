import { expect, it } from "vitest";
import { signedCall, type ConsoleIdentity } from "./tunnel";

// aspen-wire opens this same call (`a_signed_call_from_the_console_opens`),
// so the two sides sign and check the same bytes. The key is a test's.
it("signs a call to the controller for its route and address", () => {
  const id = {
    node: "console-fx",
    ed_secret: btoa(String.fromCharCode(...new Uint8Array(32).fill(7))),
    ed_public: "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=",
    x_public: "V9tLNZ8jrl4Ubk4lEgVnBHIlBjSMFQwUdT0Mkz0E1CE=",
  } as unknown as ConsoleIdentity;
  const call = signedCall(id, "acme", "https://grove.example/api/", "/cert/console", {}, 1797000000, "00112233445566778899aabbccddeeff");
  expect(call).toEqual({
    payload: "eyJ2IjoxLCJvcmciOiJhY21lIiwibmFtZSI6ImNvbnNvbGUtZngiLCJlZF9wdWJsaWMiOiI2a3BzWStLY1VncSs5VkI3RXk3RitaVkhkcTYrdm51U1FoN3FhUlJHMGl3PSIsInhfcHVibGljIjoiVjl0TE5aOGpybDRVYms0bEVnVm5CSElsQmpTTUZRd1VkVDBNa3owRTFDRT0iLCJ0byI6Imh0dHBzOi8vZ3JvdmUuZXhhbXBsZS9hcGkiLCJyb3V0ZSI6Ii9jZXJ0L2NvbnNvbGUiLCJhdCI6MTc5NzAwMDAwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsImZpZWxkcyI6e319",
    issuer: "root:fe812c12f3ab4ce6",
    sig: "0CsLKj75PvpTQYBx2i57ZOX2Vknns4Mlff3V/RGQr3zQRSgfeCjWU1iMCvszsPL/igprrf4dVUVlyPJR+dXOCA==",
  });
  expect(JSON.parse(atob(call.payload))).toMatchObject({ to: "https://grove.example/api", route: "/cert/console" });
});
