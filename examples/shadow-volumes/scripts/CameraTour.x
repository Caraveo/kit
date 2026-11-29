# Flies the camera around the plaza, dipping under the arcade roof (inside
# its shadow volume, where Z-fail keeps the shadows right) and back out.
TAKE Transform, Time, Math

CREATE CameraTour[
    EDIT FLOAT Radius: 10.0
    EDIT FLOAT Speed: 0.12

    VOID CREATE Update(FLOAT dt)[
        FLOAT A: Time.Elapsed * Speed
        FLOAT R: Radius + Math.Sin(A * 2.0) * 4.0
        FLOAT Y: 1.6 + (Math.Sin(A * 3.0) + 1.0) * 2.6
        Transform.Position: VECTOR(Math.Cos(A) * R, Y, Math.Sin(A) * R)
        Transform.LookAt(VECTOR(0, 1.2, 0), VECTOR(0, 1, 0))
    ]
]
